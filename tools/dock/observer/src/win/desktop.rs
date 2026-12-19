//! Independent readback from the primary desktop, not from the capture graph.
//! No pixel buffers are written to disk. LastPresentTime is a desktop update
//! in QPC ticks, NOT a photon or monitor scanout timestamp.
use super::{Result, number, qpc};
use crate::marker::{self, HEIGHT, Token, WIDTH};
use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND, POINT, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::ClientToScreen,
        },
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::Interface,
};

pub(super) struct Desktop {
    duplication: IDXGIOutputDuplication,
    ctx: ID3D11DeviceContext,
    stage: ID3D11Texture2D,
    bounds: RECT,
    pub luid: String,
}

#[derive(Default, Clone, Copy)]
pub(super) struct View {
    hint: (usize, usize),
    last: Option<Token>,
    presented: i64,
}

fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: no pointer is dereferenced by Rust. Dead HWND returns zero.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

impl Desktop {
    pub fn open() -> Result<Self> {
        // SAFETY: Each out argument points to initialized, uniquely borrowed
        // storage. All COM objects and immediate context stay on this thread.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let adapter = factory.EnumAdapters1(0)?;
            let output: IDXGIOutput1 = adapter.EnumOutputs(0)?.cast()?;
            let desc = output.GetDesc()?;
            let bounds = desc.DesktopCoordinates;
            if !desc.AttachedToDesktop.as_bool()
                || bounds.left != 0
                || bounds.top != 0
                || desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
            {
                return Err("require primary unrotated desktop".into());
            }
            let id = adapter.GetDesc1()?.AdapterLuid;
            let luid = format!("luid_0x{:08x}_0x{:08x}", id.HighPart, id.LowPart);
            let mut device = None;
            let mut ctx = None;
            D3D11CreateDevice(
                &adapter.cast::<IDXGIAdapter>()?,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
            let device = device.ok_or("no D3D device")?;
            let duplication = output.DuplicateOutput(&device)?;
            let mut stage = None;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: WIDTH as u32,
                    Height: HEIGHT as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut stage),
            )?;
            Ok(Self {
                duplication,
                ctx: ctx.ok_or("no D3D context")?,
                stage: stage.ok_or("no staging texture")?,
                bounds,
                luid,
            })
        }
    }

    pub fn frame(&self, live: &Value, views: &mut [View; 2]) -> Result<Vec<Value>> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: The bounded wait keeps the observer responsive to stop.
        match unsafe {
            self.duplication
                .AcquireNextFrame(12, &mut info, &mut resource)
        } {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
            Ok(()) => (),
        }
        let outcome = (|| -> Result<Vec<Value>> {
            let mut rows = Vec::new();
            let visual_arm = if live["schema"] == "rf1733-direct-callback-v1" {
                matches!(live["arm"].as_str(), Some("floating" | "b0-keys"))
            } else if live["schema"] == "rf1733-separation-callback-v1" {
                matches!(
                    live["arm"].as_str(),
                    Some("floating" | "floating-320x240" | "b0-keys" | "b0-320x240")
                )
            } else if matches!(
                live["schema"].as_str(),
                Some("rf1735-production-callback-v1" | "rf1795-production-soak-v1")
            ) {
                matches!(live["arm"].as_str(), Some("floating" | "prod-l1-direct"))
            } else {
                matches!(
                    live["arm"].as_str(),
                    Some("composed" | "resize" | "keys" | "pair")
                )
            };
            if live["stage"] != "start"
                || !visual_arm
                || info.LastPresentTime == 0
                || info.LastPresentTime < number(live, "start_qpc")?
            {
                return Ok(rows);
            }
            if info.AccumulatedFrames == 0
                || info.LastPresentTime > qpc()?
                || info.ProtectedContentMaskedOut.as_bool()
            {
                return Err("unattributed desktop update".into());
            }
            let frame = resource
                .as_ref()
                .ok_or("missing desktop resource")?
                .cast::<ID3D11Texture2D>()?;
            // Commit both streams atomically: a bad sibling must not
            // consume the primary event without writing its receipt.
            let mut pending = *views;
            for (i, prefix) in ["", "sibling_"].into_iter().enumerate() {
                if i == 1 && live["arm"] != "pair" {
                    break;
                }
                if let Some(row) = self.observe(&frame, &info, live, prefix, &mut pending[i])? {
                    rows.push(row)
                }
            }
            *views = pending;
            Ok(rows)
        })();
        drop(resource);
        // SAFETY: Exactly one release follows each successful acquire, on
        // cursor-only, occluded, malformed and failed-copy paths as well.
        unsafe { self.duplication.ReleaseFrame()? };
        outcome
    }

    fn observe(
        &self,
        frame: &ID3D11Texture2D,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        live: &Value,
        prefix: &str,
        view: &mut View,
    ) -> Result<Option<Value>> {
        let get = |key: &str| number(live, &format!("{prefix}{key}"));
        let pid = u32::try_from(get("pid")?)?;
        let host = u32::try_from(number(live, "host_pid")?)?;
        let dock = HWND(get("dock_hwnd")? as *mut _);
        let editor = HWND(get("editor_hwnd")? as *mut _);
        let mut origin = POINT::default();
        let mut rect = RECT::default();
        let dock_owner = live["dock_owner_pid"].as_u64().unwrap_or(u64::from(host));
        if owner(editor) != pid || u64::from(owner(dock)) != dock_owner {
            return Err("foreign HWND".into());
        }
        // SAFETY: All window calls use OS handles and local out parameters.
        unsafe {
            GetClientRect(dock, &mut rect)?;
            ClientToScreen(dock, &mut origin).ok()?;
            if !IsWindowVisible(dock).as_bool()
                || IsIconic(dock).as_bool()
                || GetDpiForWindow(dock) != 96
                || GetDpiForWindow(editor) != 96
                || rect.right < WIDTH as i32
                || rect.bottom < HEIGHT as i32
                || origin.x < 0
                || origin.y < 0
                || origin.x > self.bounds.right - WIDTH as i32
                || origin.y > self.bounds.bottom - HEIGHT as i32
            {
                return Err(format!(
                    "offscreen, DPI or clipped marker: visible={} iconic={} dpi_dock={} dpi_editor={} client={}x{} origin={},{} bounds={},{}",
                    IsWindowVisible(dock).as_bool(),
                    IsIconic(dock).as_bool(),
                    GetDpiForWindow(dock),
                    GetDpiForWindow(editor),
                    rect.right,
                    rect.bottom,
                    origin.x,
                    origin.y,
                    self.bounds.right,
                    self.bounds.bottom,
                )
                .into());
            }
            for (x, y) in [
                (0, 0),
                (WIDTH - 1, 0),
                (0, HEIGHT - 1),
                (WIDTH - 1, HEIGHT - 1),
                (WIDTH / 2, HEIGHT / 2),
            ] {
                let hit = WindowFromPoint(POINT {
                    x: origin.x + x as i32,
                    y: origin.y + y as i32,
                });
                let same_surface = hit == dock
                    || hit == editor
                    || IsChild(editor, hit).as_bool()
                    || GetAncestor(hit, GA_ROOT) == dock;
                if !same_surface {
                    let hit_pid = owner(hit);
                    let mut class = [0u16; 128];
                    let len = GetClassNameW(hit, &mut class);
                    let class = String::from_utf16_lossy(&class[..len as usize]);
                    return Err(format!(
                        "dock occluded at {},{} by hwnd {} pid {} class {}",
                        origin.x + x as i32,
                        origin.y + y as i32,
                        hit.0 as usize,
                        hit_pid,
                        class,
                    )
                    .into());
                }
            }
        }
        let token = self.copy(frame, origin, pid, &mut view.hint)?;
        let child = HWND(token.child as usize as *mut _);
        // SAFETY: Verify the decoded child against the declared editor, not
        // merely the foreground PID (a sibling can own a different view).
        unsafe {
            if owner(child) != pid || (child != editor && !IsChild(editor, child).as_bool()) {
                return Err("unbound editor token".into());
            }
            GetClientRect(child, &mut rect)?;
        }
        // The initial desktop can still show the pre-roll token. Never
        // admit it or tolerate a return to it after a live observation.
        let start = number(live, "start_qpc")?;
        if view.last.is_none() && token.qpc < start {
            return Ok(None);
        }
        if !token.validate(view.last, start, info.LastPresentTime)? {
            return Ok(None);
        }
        if info.LastPresentTime <= view.presented {
            return Err("desktop clock reversal".into());
        }
        let mut row = json!({
            "source":"DXGI_OUTDUPL_FRAME_INFO.LastPresentTime",
            "run_id":live["run_id"],"arm":live["arm"],"pid":pid,
            "host_pid":host,"qpc_hz":live["qpc_hz"],"editor_hwnd":get("editor_hwnd")?,
            "child_hwnd":token.child,"dock_hwnd":get("dock_hwnd")?,
            "generation":token.generation,
            "wgc_generation":if live["schema"] == "rf1242-native-v1" {
                json!(get("generation")?)
            } else {
                live["generation"].clone()
            },
            "seq":token.seq,"child_qpc":token.qpc,"present_qpc":info.LastPresentTime,
            "accumulated_frames":info.AccumulatedFrames,"width":rect.right,"height":rect.bottom,
            "marker_event":token.event,"marker_kind":token.kind,
            "adapter":self.luid,"observer_pid":std::process::id(),
        });
        if !live["segment_index"].is_null() {
            row["segment_index"] = live["segment_index"].clone();
        }
        if token.event > view.last.map_or(0, |prev| prev.event) {
            row["input_id"] = json!(token.event);
            row["input_kind"] = json!(if token.kind == 3 { "click" } else { "key" });
            row["input_source"] = json!(match token.kind {
                1 => "wire",
                2 => "wm_keydown",
                _ => "wm_lbuttondown",
            });
        }
        view.last = Some(token);
        view.presented = info.LastPresentTime;
        Ok(Some(row))
    }

    fn copy(
        &self,
        frame: &ID3D11Texture2D,
        p: POINT,
        pid: u32,
        hint: &mut (usize, usize),
    ) -> Result<Token> {
        let x = p.x as u32;
        let y = p.y as u32;
        let roi = D3D11_BOX {
            left: x,
            top: y,
            right: x + WIDTH as u32,
            bottom: y + HEIGHT as u32,
            front: 0,
            back: 1,
        };
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Require a matching BGRA resource, in-bounds source box,
        // and a successful synchronous read map. No mapped reference escapes.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            frame.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
                || desc.Width < roi.right
                || desc.Height < roi.bottom
            {
                return Err("unknown output layout".into());
            }
            self.ctx
                .CopySubresourceRegion(&self.stage, 0, 0, 0, 0, frame, 0, Some(&roi));
            self.ctx
                .Map(&self.stage, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let stride = map.RowPitch as usize;
            let token = if map.pData.is_null() || !(WIDTH * 4..=1 << 20).contains(&stride) {
                None
            } else {
                // Do not form a slice over uninitialized row padding.
                let mut pixels = [[0u8; WIDTH * 4]; HEIGHT];
                for (index, row) in pixels.iter_mut().enumerate() {
                    row.copy_from_slice(std::slice::from_raw_parts(
                        map.pData.cast::<u8>().add(index * stride),
                        WIDTH * 4,
                    ));
                }
                marker::read(pixels.as_flattened(), WIDTH * 4, pid, hint)
            };
            self.ctx.Unmap(&self.stage, 0);
            token.ok_or_else(|| "missing, corrupted or foreign fixture token".into())
        }
    }
}
