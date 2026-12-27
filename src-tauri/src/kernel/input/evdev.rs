//! S3 捕获层 · evdev：把 Linux 输入设备的原始字节解成稳定键名。
//!
//! 为什么自己解 `/dev/input/event*` 而不引 evdev crate：只需要 24 字节的
//! `struct input_event` 和十几条键码，引一个 crate 反而把「设备差异」这层
//! 藏进依赖里，出问题时更难查（本机锁 offline，能少一个依赖就少一个）。
//!
//! 层边界：本文件只到「稳定键名 + 按下/抬起 + 时间」，动作归一在
//! [`super::normalize`]，节奏与去抖在 [`super::policy`]。捕获层不认识 `nav_up`。
use std::io::Read;
use std::path::Path;

/// `struct input_event`（64 位）：timeval(16) + type(2) + code(2) + value(4) = 24。
pub const EVENT_SIZE: usize = 24;

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;

/// 一次解码后的原始事件。
#[derive(Debug, Clone, PartialEq)]
pub enum EvdevEvent {
    /// 键事件：按下/抬起/自动重复。
    Key {
        code: u16,
        state: KeyState,
        at_ms: u64,
    },
    /// 相对位移（滚轮 = REL_WHEEL 8）。
    Rel { code: u16, value: i32 },
    /// 绝对坐标（触摸）。
    Abs { code: u16, value: i32 },
    /// 同步标记（一帧结束）。
    Syn,
    /// 其它类型：捕获层不关心，交给上层忽略。
    Other { kind: u16, code: u16, value: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Release,
    Press,
    /// 内核的自动重复（value=2）：策略层要忽略它，连发节奏由我们自己控。
    AutoRepeat,
}

/// 从 24 字节解一条事件。长度不足返回 `None`（不让半个事件污染状态）。
pub fn decode(buf: &[u8]) -> Option<EvdevEvent> {
    if buf.len() < EVENT_SIZE {
        return None;
    }
    let sec = i64::from_ne_bytes(buf[0..8].try_into().ok()?);
    let usec = i64::from_ne_bytes(buf[8..16].try_into().ok()?);
    let kind = u16::from_ne_bytes(buf[16..18].try_into().ok()?);
    let code = u16::from_ne_bytes(buf[18..20].try_into().ok()?);
    let value = i32::from_ne_bytes(buf[20..24].try_into().ok()?);
    let at_ms = (sec.max(0) as u64) * 1_000 + (usec.max(0) as u64) / 1_000;

    Some(match kind {
        EV_SYN => EvdevEvent::Syn,
        EV_KEY => EvdevEvent::Key {
            code,
            state: match value {
                0 => KeyState::Release,
                1 => KeyState::Press,
                _ => KeyState::AutoRepeat,
            },
            at_ms,
        },
        EV_REL => EvdevEvent::Rel { code, value },
        EV_ABS => EvdevEvent::Abs { code, value },
        other => EvdevEvent::Other {
            kind: other,
            code,
            value,
        },
    })
}

/// 键码 → 稳定键名（与 `normalize` 的键表同一套命名，全部小写）。
pub fn key_name(code: u16) -> Option<&'static str> {
    Some(match code {
        1 => "escape",
        28 => "enter",
        57 => "space",
        29 => "leftctrl",
        24 => "o",
        20 => "t",
        33 => "f",
        35 => "h",
        25 => "p",
        49 => "n",
        50 => "m",
        102 => "home",
        103 => "arrowup",
        105 => "arrowleft",
        106 => "arrowright",
        108 => "arrowdown",
        104 => "pageup",
        109 => "pagedown",
        113 => "mute",
        114 => "volumedown",
        115 => "volumeup",
        139 => "menu",
        158 => "back",
        272 => "mouseleft",
        273 => "mouseright",
        _ => return None,
    })
}

/// `/proc/bus/input/devices` 里的一台设备（只取分发所需字段）。
#[derive(Debug, Clone, PartialEq)]
pub struct InputDevice {
    pub name: String,
    pub handlers: Vec<String>,
}

impl InputDevice {
    /// 该设备对应的 event 节点（`event3` → `/dev/input/event3`）。
    pub fn event_node(&self) -> Option<String> {
        self.handlers
            .iter()
            .find(|h| h.starts_with("event"))
            .map(|h| format!("/dev/input/{h}"))
    }
}

/// 解析 `/proc/bus/input/devices`。块之间空行分隔，字段为 `N: Name="..."` 形式。
pub fn parse_proc_devices(text: &str) -> Vec<InputDevice> {
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    let mut handlers: Vec<String> = Vec::new();

    let flush =
        |name: &mut Option<String>, handlers: &mut Vec<String>, out: &mut Vec<InputDevice>| {
            if let Some(n) = name.take() {
                out.push(InputDevice {
                    name: n,
                    handlers: std::mem::take(handlers),
                });
            } else {
                handlers.clear();
            }
        };

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            flush(&mut name, &mut handlers, &mut out);
            continue;
        }
        if let Some(rest) = line.strip_prefix("N: Name=") {
            name = Some(rest.trim_matches('"').to_string());
        } else if let Some(rest) = line.strip_prefix("H: Handlers=") {
            handlers = rest.split_whitespace().map(|s| s.to_string()).collect();
        }
    }
    flush(&mut name, &mut handlers, &mut out);
    out
}

/// 扫描本机输入设备。读不到（无权限/无该文件）返回空表，不 panic——
/// 无输入设备的容器里跑门禁是常态，不该因此失败。
pub fn scan_devices() -> Vec<InputDevice> {
    std::fs::read_to_string("/proc/bus/input/devices")
        .map(|t| parse_proc_devices(&t))
        .unwrap_or_default()
}

/// 真读一个 event 节点，回调每条解码事件。返回读到的字节数与事件数。
///
/// 只用于真机/手动验收：读 `/dev/input` 通常需要 `input` 组权限。
pub fn read_events(
    path: &Path,
    max_events: usize,
    mut on_event: impl FnMut(EvdevEvent),
) -> std::io::Result<(usize, usize)> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = [0u8; EVENT_SIZE];
    let mut bytes = 0;
    let mut count = 0;
    while count < max_events {
        match f.read_exact(&mut buf) {
            Ok(()) => {
                bytes += EVENT_SIZE;
                if let Some(ev) = decode(&buf) {
                    count += 1;
                    on_event(ev);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
    }
    Ok((bytes, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event_bytes(sec: i64, usec: i64, kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut b = Vec::with_capacity(EVENT_SIZE);
        b.extend_from_slice(&sec.to_ne_bytes());
        b.extend_from_slice(&usec.to_ne_bytes());
        b.extend_from_slice(&kind.to_ne_bytes());
        b.extend_from_slice(&code.to_ne_bytes());
        b.extend_from_slice(&value.to_ne_bytes());
        assert_eq!(b.len(), EVENT_SIZE, "input_event 必须是 24 字节（64 位）");
        b
    }

    #[test]
    fn decodes_key_press_with_timestamp() {
        let b = event_bytes(1_700, 250_000, EV_KEY, 105, 1);
        assert_eq!(
            decode(&b),
            Some(EvdevEvent::Key {
                code: 105,
                state: KeyState::Press,
                at_ms: 1_700_250
            })
        );
    }

    #[test]
    fn decodes_release_and_autorepeat() {
        assert_eq!(
            decode(&event_bytes(0, 0, EV_KEY, 57, 0)),
            Some(EvdevEvent::Key {
                code: 57,
                state: KeyState::Release,
                at_ms: 0
            })
        );
        assert_eq!(
            decode(&event_bytes(0, 0, EV_KEY, 57, 2)),
            Some(EvdevEvent::Key {
                code: 57,
                state: KeyState::AutoRepeat,
                at_ms: 0
            })
        );
    }

    #[test]
    fn short_buffer_is_rejected() {
        assert_eq!(decode(&[0u8; 10]), None, "半个事件不能当完整事件用");
    }

    #[test]
    fn keycodes_map_to_stable_names() {
        assert_eq!(key_name(105), Some("arrowleft"));
        assert_eq!(key_name(28), Some("enter"));
        assert_eq!(key_name(113), Some("mute"));
        assert_eq!(key_name(999), None, "未知键必须是 None，不能编个名字");
    }

    #[test]
    fn proc_devices_parse_pairs_name_with_event_node() {
        let text = r#"
I: Bus=0003 Vendor=1d6b Product=0104 Version=0104
N: Name="G23 Pro Remote"
P: Phys=usb-0000:00:14.0-1/input0
H: Handlers=sysrq kbd leds event3

I: Bus=0003 Vendor=046d Product=c52b Version=0111
N: Name="USB Optical Mouse"
H: Handlers=mouse0 event5
"#;
        let devs = parse_proc_devices(text);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].name, "G23 Pro Remote");
        assert_eq!(devs[0].event_node().as_deref(), Some("/dev/input/event3"));
        assert_eq!(devs[1].event_node().as_deref(), Some("/dev/input/event5"));
    }

    #[test]
    fn device_without_event_handler_has_no_node() {
        let dev = InputDevice {
            name: "ghost".into(),
            handlers: vec!["mouse0".into()],
        };
        assert_eq!(dev.event_node(), None);
    }
}
