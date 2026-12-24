//! Allocation-before-copy result boundary budget. Luau table pairs
//! are raw iteration (no metamethods); no script runs between the
//! preflight and the actual lift, so shared references must be charged
//! for **each occurrence** in the expanded neutral value tree.

use std::mem::size_of;

use mlua::{Lua, Value as LuaValue};
use ruviform_script::budget::ExecutionBudget;
use ruviform_script::canonical::canonical_value;
use ruviform_script::value::{ScriptError, ScriptErrorKind, ScriptValue};

use super::{MAX_LIFT_NODES, MAX_VALUE_DEPTH, number_value};

/// Fixed native bookkeeping allowance, independent of script output.
/// Larger variable host allocations are separately reserved per node,
/// key, value and canonical byte before materialization. This is not a
/// process-RSS limit, nor an allowance for another script/session.
pub(super) const FIXED_HOST_RESERVE: usize = 128 * 1024;

/// Conservative B-tree node capacity/metadata allowance for the
/// locked Rust toolchain's 11-key nodes, including internal links.
/// Reserve multiple nodes at each potential split boundary.
const RECORD_NODE_BYTES: usize = 16 * size_of::<(String, ScriptValue, usize)>() + 128;

/// A canonical String may grow geometrically, and JSON escaping may
/// produce another temporary String. The artifact constructor also
/// canonicalizes the payload while the first canonical String lives.
const CANONICAL_BYTES_FACTOR: usize = 8;

struct Preflight<'a> {
    lua: &'a Lua,
    memory_limit: Option<usize>,
    output_limit: Option<u64>,
    // This is the total conservative reservation, not a live counter.
    reserved: usize,
    output: u64,
    nodes: usize,
    // return_value, artifact payload, and constructor digest clone.
    copies: usize,
}

fn memory_exceeded() -> ScriptError {
    ScriptError::new(
        ScriptErrorKind::BudgetExceeded,
        "memory budget exceeded while preparing the script result",
    )
}

pub(super) fn preflight(
    lua: &Lua,
    value: &LuaValue,
    budget: &ExecutionBudget,
    artifact: bool,
) -> Result<(), ScriptError> {
    if budget.max_memory_bytes.is_none() && budget.max_output_bytes.is_none() {
        return Ok(());
    }
    let memory_limit = budget
        .max_memory_bytes
        .map(usize::try_from)
        .transpose()
        .map_err(|_| memory_exceeded())?;
    let mut check = Preflight {
        lua,
        memory_limit,
        output_limit: budget.max_output_bytes,
        reserved: FIXED_HOST_RESERVE,
        output: 0,
        nodes: MAX_LIFT_NODES,
        copies: if artifact { 3 } else { 1 },
    };
    check.visit(value, 0)?;
    if let Some(limit) = memory_limit {
        // No further script evaluation occurs. The VM and Rust result
        // must coexist within the same limit, including temporary VM
        // allocations during the second raw table traversal.
        let remaining = limit
            .checked_sub(check.reserved)
            .filter(|n| *n > 0 && *n >= lua.used_memory())
            .ok_or_else(memory_exceeded)?;
        lua.set_memory_limit(remaining).map_err(|e| {
            ScriptError::new(
                ScriptErrorKind::Backend,
                format!("failed to reserve host result memory: {e}"),
            )
        })?;
    }
    Ok(())
}

impl Preflight<'_> {
    fn charge_memory(&mut self, amount: usize) -> Result<(), ScriptError> {
        if let Some(limit) = self.memory_limit {
            self.reserved = self
                .reserved
                .checked_add(amount)
                .ok_or_else(memory_exceeded)?;
            if self
                .reserved
                .checked_add(self.lua.used_memory())
                .is_none_or(|n| n > limit)
            {
                return Err(memory_exceeded());
            }
        }
        Ok(())
    }

    fn charge_payload(&mut self, bytes: usize) -> Result<(), ScriptError> {
        self.charge_memory(bytes.checked_mul(self.copies).ok_or_else(memory_exceeded)?)
    }

    fn charge_output(&mut self, bytes: usize) -> Result<(), ScriptError> {
        self.output = self
            .output
            .checked_add(u64::try_from(bytes).map_err(|_| memory_exceeded())?)
            .ok_or_else(memory_exceeded)?;
        if let Some(limit) = self.output_limit
            && self.output > limit
        {
            return Err(ScriptError::new(
                ScriptErrorKind::BudgetExceeded,
                format!("output size exceeds budget {limit}"),
            ));
        }
        self.charge_memory(
            bytes
                .checked_mul(CANONICAL_BYTES_FACTOR)
                .ok_or_else(memory_exceeded)?,
        )
    }

    fn visit(&mut self, value: &LuaValue, depth: usize) -> Result<(), ScriptError> {
        if depth > MAX_VALUE_DEPTH {
            return Err(ScriptError::new(
                ScriptErrorKind::Internal,
                format!("value nesting exceeds {MAX_VALUE_DEPTH}"),
            ));
        }
        match value {
            LuaValue::Nil => self.charge_output(4),
            LuaValue::Boolean(b) => self.charge_output(if *b { 4 } else { 5 }),
            LuaValue::Integer(i) => self.charge_output(i.to_string().len()),
            LuaValue::Number(f) => {
                // Scalar numeric serialization is bounded in size and
                // uses the authoritative canonical implementation.
                let repr = canonical_value(&number_value(*f)).map_err(|e| {
                    ScriptError::new(ScriptErrorKind::Internal, e.to_string())
                })?;
                self.charge_output(repr.len())
            }
            LuaValue::String(s) => {
                let text = s.to_str().map_err(|_| {
                    ScriptError::new(ScriptErrorKind::Internal, "non-UTF-8 Luau string")
                })?;
                self.charge_string(&text)
            }
            LuaValue::Table(t) => self.visit_table(t, depth),
            _ => Err(ScriptError::new(
                ScriptErrorKind::Unsupported,
                "unsupported Luau value type",
            )),
        }
    }

    fn charge_string(&mut self, text: &str) -> Result<(), ScriptError> {
        // serde_json's quoted UTF-8 string grammar. Count without
        // allocating either the copied String or its escaped form.
        let bytes = escaped_json_len(text).ok_or_else(memory_exceeded)?;
        self.charge_output(bytes)?;
        self.charge_payload(text.len())
    }

    fn visit_table(&mut self, table: &mlua::Table, depth: usize) -> Result<(), ScriptError> {
        self.charge_output(2)?; // braces/brackets
        let mut strings = 0_usize;
        let mut ints = 0_usize;
        for pair in table.clone().pairs::<LuaValue, LuaValue>() {
            self.nodes = self.nodes.checked_sub(1).ok_or_else(|| {
                ScriptError::new(
                    ScriptErrorKind::Internal,
                    format!("lifted value exceeds {MAX_LIFT_NODES} nodes"),
                )
            })?;
            let (key, value) = pair.map_err(|e| {
                let kind = if matches!(e, mlua::Error::MemoryError(_)) {
                    ScriptErrorKind::BudgetExceeded
                } else {
                    ScriptErrorKind::Runtime
                };
                ScriptError::new(kind, format!("table iteration: {e}"))
            })?;
            if strings + ints > 0 {
                self.charge_output(1)?; // comma
            }
            match key {
                LuaValue::String(s) => {
                    strings += 1;
                    if strings == 1 {
                        self.charge_payload(RECORD_NODE_BYTES)?;
                    } else if strings.is_multiple_of(5) {
                        // Every non-root B-tree node has at least five
                        // keys; reserve excess node slots before split.
                        self.charge_payload(3 * RECORD_NODE_BYTES)?;
                    }
                    let text = s.to_str().map_err(|_| {
                        ScriptError::new(ScriptErrorKind::Internal, "non-UTF-8 table key")
                    })?;
                    self.charge_string(&text)?;
                    self.charge_output(1)?; // colon
                }
                LuaValue::Integer(_) => {
                    ints += 1;
                    // Temporary Vec<(i64, ScriptValue)> growth, then
                    // final array storage (and its artifact copies).
                    self.charge_payload(4 * size_of::<(i64, ScriptValue)>())?;
                }
                _ => {
                    return Err(ScriptError::new(
                        ScriptErrorKind::Internal,
                        "unsupported table key type",
                    ));
                }
            }
            // A mixed table has no neutral representation, even if
            // it fits the budgets. Sparse integer keys are checked by
            // the actual lift, within the reserved memory.
            if strings > 0 && ints > 0 {
                return Err(ScriptError::new(
                    ScriptErrorKind::Internal,
                    "mixed string/integer keys have no record form",
                ));
            }
            self.visit(&value, depth + 1)?;
        }
        Ok(())
    }
}

fn escaped_json_len(text: &str) -> Option<usize> {
    text.bytes().try_fold(2_usize, |n, b| {
        let width = match b {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
            0..=0x1f => 6,
            _ => 1,
        };
        n.checked_add(width)
    })
}
