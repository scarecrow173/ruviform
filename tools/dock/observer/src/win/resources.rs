use super::{Result, number, qpc};
use crate::gpu::{self, Counters};
use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM},
        System::{
            Performance::*,
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::*,
        },
        UI::WindowsAndMessaging::{EnumChildWindows, EnumWindows, GetWindowThreadProcessId},
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: Process owns the sole handle returned by OpenProcess.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Process {
    fn open(pid: u32, expected: &str) -> Result<Self> {
        // SAFETY: Request only query and PSAPI statistics access. Verify
        // the intended fixture executable, never read process memory.
        unsafe {
            let handle = Self(OpenProcess(
                PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
                false,
                pid,
            )?);
            let mut name = [0u16; 1024];
            let mut len = name.len() as u32;
            QueryFullProcessImageNameW(
                handle.0,
                PROCESS_NAME_FORMAT(0),
                PWSTR(name.as_mut_ptr()),
                &mut len,
            )?;
            let exe = String::from_utf16(&name[..len as usize])?;
            if !exe
                .rsplit('\\')
                .next()
                .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
            {
                return Err("unexpected target executable".into());
            }
            Ok(handle)
        }
    }

    fn read(&self, pid: u32, totals: &mut Total) -> Result<Value> {
        fn ticks(f: FILETIME) -> u64 {
            u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)
        }
        let mut start = FILETIME::default();
        let mut end = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let mut handles = 0;
        let mut memory = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: writable locals match the Win32 ABI; EX is selected
        // by the size argument and includes PROCESS_MEMORY_COUNTERS.
        unsafe {
            GetProcessTimes(self.0, &mut start, &mut end, &mut kernel, &mut user)?;
            if ticks(end) != 0 {
                return Err("measurement target exited".into());
            }
            GetProcessHandleCount(self.0, &mut handles)?;
            K32GetProcessMemoryInfo(self.0, (&raw mut memory).cast(), memory.cb).ok()?;
        }
        let cpu = ticks(kernel) + ticks(user);
        totals.cpu += cpu;
        totals.private += memory.PrivateUsage;
        totals.working_set += memory.WorkingSetSize;
        totals.handles += handles;
        Ok(
            json!({"pid":pid,"born_100ns":ticks(start).to_string(),"cpu_100ns":cpu,
              "private_bytes":memory.PrivateUsage,"working_set_bytes":memory.WorkingSetSize,
              "handles":handles}),
        )
    }
}

#[derive(Default)]
struct Total {
    cpu: u64,
    private: usize,
    working_set: usize,
    handles: u32,
}

fn windows(pids: &[u32]) -> Result<u32> {
    struct Count<'a> {
        pids: &'a [u32],
        n: u32,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let mut pid = 0;
        // SAFETY: synchronous enumeration on this stack; only short
        // borrows of Count are used and no reference crosses recursion.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let count = &mut *(param.0 as *mut Count<'_>);
            if count.pids.contains(&pid) {
                count.n += 1;
            }
        }
        BOOL(1)
    }
    unsafe extern "system" fn top(hwnd: HWND, param: LPARAM) -> BOOL {
        // SAFETY: same synchronous enumeration; EnumChildWindows already
        // descends recursively. No HWND or text is retained.
        unsafe {
            let _ = visit(hwnd, param);
            let _ = EnumChildWindows(Some(hwnd), Some(visit), param);
        }
        BOOL(1)
    }
    let mut count = Count { pids, n: 0 };
    // SAFETY: Count remains live until all callbacks return.
    unsafe { EnumWindows(Some(top), LPARAM((&raw mut count) as isize))? }
    Ok(count.n)
}

pub struct Pdh {
    query: PDH_HQUERY,
    counters: [PDH_HCOUNTER; 3],
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: Closing one query destroys all its counter handles.
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
impl Pdh {
    pub fn new() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: Local machine only, fixed NUL-terminated English paths
        // (driver counters may be unavailable). Prime rate counters once.
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut result = Self {
                query,
                counters: [PDH_HCOUNTER::default(); 3],
            };
            let paths = [
                w!(r"\GPU Engine(*)\Utilization Percentage"),
                w!(r"\GPU Process Memory(*)\Dedicated Usage"),
                w!(r"\GPU Process Memory(*)\Shared Usage"),
            ];
            for (counter, path) in result.counters.iter_mut().zip(paths) {
                if PdhAddEnglishCounterW(query, path, 0, counter) != 0 {
                    return None;
                }
            }
            PdhCollectQueryData(query);
            Some(result)
        }
    }

    fn sample(&self, pids: &[u32]) -> [Option<Counters>; 3] {
        // SAFETY: Query and owned counters stay open through retrieval.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return [None, None, None];
        }
        self.counters.map(|c| Self::values(c, pids))
    }

    fn values(counter: PDH_HCOUNTER, pids: &[u32]) -> Option<Counters> {
        type Item = PDH_FMT_COUNTERVALUE_ITEM_W;
        let mut size = 0;
        let mut count = 0;
        // SAFETY: First query asks for a byte count, then allocate an aligned
        // array large enough for both the item array and inline name strings.
        // Reject races if the second call needs more storage; no stale reuse.
        unsafe {
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
                != PDH_MORE_DATA
                || size == 0
                || size > 16 * 1024 * 1024
            {
                return None;
            }
            let mut data = vec![Item::default(); (size as usize).div_ceil(size_of::<Item>())];
            if PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(data.as_mut_ptr()),
            ) != 0
            {
                return None;
            }
            let mut rows = Counters::new();
            for item in data.get(..count as usize)? {
                if item.szName.is_null() {
                    return None;
                }
                let name = item.szName.to_string().ok()?.to_ascii_lowercase();
                if gpu::target(&name, pids).is_none() {
                    continue;
                }
                if item.FmtValue.CStatus > 1 {
                    return None;
                }
                let value = item.FmtValue.Anonymous.doubleValue;
                if !value.is_finite() || rows.insert(name, value).is_some() {
                    return None;
                }
            }
            Some(rows)
        }
    }
}

pub struct Group {
    pids: Vec<u32>,
    processes: Vec<Process>,
}

impl Group {
    pub fn open(live: &Value) -> Result<Self> {
        let mut pids = vec![
            u32::try_from(number(live, "host_pid")?)?,
            u32::try_from(number(live, "pid")?)?,
        ];
        if !live["sibling_pid"].is_null() {
            pids.push(u32::try_from(number(live, "sibling_pid")?)?)
        }
        let mut processes = Vec::new();
        for (i, &pid) in pids.iter().enumerate() {
            if pids[..i].contains(&pid) {
                return Err("aliased process".into());
            }
            let fallback = if i == 0 {
                "plugin-dock-c4-device.exe"
            } else {
                "ruviform-plugin-test-vst3-l1-runner.exe"
            };
            let key = if i == 0 { "host_exe" } else { "child_exe" };
            let name = live[key].as_str().unwrap_or(fallback);
            processes.push(Process::open(pid, name)?)
        }
        Ok(Self { pids, processes })
    }

    pub fn alive(&self) -> Result<()> {
        for h in &self.processes {
            let mut code = 0;
            // SAFETY: retained query handle and a valid out pointer.
            unsafe {
                GetExitCodeProcess(h.0, &mut code)?;
            }
            if code != 259 {
                return Err("device runner or fixture exited".into());
            }
        }
        Ok(())
    }

    pub fn sample(
        &self,
        live: &Value,
        phase: &str,
        pdh: Option<&Pdh>,
        adapter: Option<&str>,
    ) -> Result<Value> {
        let stamp = qpc()?;
        let mut total = Total::default();
        let mut proc = Vec::new();
        for (&pid, p) in self.pids.iter().zip(&self.processes) {
            proc.push(p.read(pid, &mut total)?)
        }
        let hwnds = windows(&self.pids).ok();
        let [engines, dedicated, shared] = pdh.map(|p| p.sample(&self.pids)).unwrap_or_default();
        let busy = adapter.and_then(|a| gpu::busiest(engines.as_ref()?, &self.pids, a));
        let bytes = adapter
            .and_then(|a| gpu::exclusive(dedicated.as_ref()?, shared.as_ref()?, &self.pids, a));
        let host_busy = adapter.and_then(|a| gpu::host_busiest(engines.as_ref()?, &self.pids, a));
        let host_bytes = adapter.and_then(|a| gpu::host_dedicated(dedicated.as_ref()?, &self.pids, a));
        Ok(json!({
            "run_id":live["run_id"],"arm":live["arm"],"pid":live["pid"],"phase":phase,
            "qpc_hz":live["qpc_hz"],"qpc":stamp,"read_end_qpc":qpc()?,
            "processes":proc,"observer_pid":std::process::id(),"adapter":adapter,
            "cpu_100ns":total.cpu,"private_bytes":total.private,"working_set_bytes":total.working_set,
            "handles":total.handles,"hwnds":hwnds,
            "gpu_percent":busy,"gpu_bytes":bytes,"gpu_host_percent":host_busy,
            "gpu_host_dedicated_bytes":host_bytes,"gpu_engines":engines,
            "gpu_dedicated":dedicated,"gpu_shared":shared,
            "textures":null,"leases":null
        }))
    }
}
