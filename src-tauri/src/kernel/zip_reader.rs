//! 最小 ZIP 读取/打包（.fxp 插件包 = zip，§4.10.4）。
//! 支持 stored(0)/deflate(8)；CRC32 校验；解压输出路径严格限制防穿越。
use std::io::Read;

#[derive(Debug, Clone, PartialEq)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

/// 路径安全：拒绝绝对路径、`..`、反斜杠/盘符混淆、空段（§4.10.4 防穿越）。
pub fn is_safe_entry_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') {
        return false;
    }
    if name.contains('\\') || name.contains(':') {
        return false;
    }
    name.split('/').all(|seg| !seg.is_empty() && seg != "..")
}

fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn u32le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// 解析 zip：扫 EOCD → 中央目录 → 按 local header 提取。
pub fn read_zip(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    // 1) 找 EOCD（0x06054b50），从尾部逐字节向前扫（注释 ≤64KB）
    let mut eocd = None;
    let scan_from = bytes.len().saturating_sub(65557 + 22);
    let mut i = bytes.len();
    while i > scan_from {
        i -= 1;
        if i + 4 <= bytes.len() && u32le(bytes, i) == 0x06054b50 {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.ok_or("EOCD not found")?;
    let count = u16le(bytes, eocd + 10) as usize;
    let cd_off = u32le(bytes, eocd + 16) as usize;

    let mut entries = Vec::new();
    let mut p = cd_off;
    for _ in 0..count {
        if p + 46 > bytes.len() || u32le(bytes, p) != 0x02014b50 {
            return Err("bad central directory".into());
        }
        let method = u16le(bytes, p + 10);
        let crc = u32le(bytes, p + 16);
        let csize = u32le(bytes, p + 20) as usize;
        let name_len = u16le(bytes, p + 28) as usize;
        let extra_len = u16le(bytes, p + 30) as usize;
        let comment_len = u16le(bytes, p + 32) as usize;
        let local_off = u32le(bytes, p + 42) as usize;
        let name = String::from_utf8_lossy(&bytes[p + 46..p + 46 + name_len]).into_owned();
        if !is_safe_entry_name(&name) {
            return Err(format!("unsafe zip entry: {name}"));
        }
        // 2) local header：数据区在其名字+额外字段之后
        if local_off + 30 > bytes.len() || u32le(bytes, local_off) != 0x04034b50 {
            return Err(format!("bad local header: {name}"));
        }
        let l_name = u16le(bytes, local_off + 26) as usize;
        let l_extra = u16le(bytes, local_off + 28) as usize;
        let data_start = local_off + 30 + l_name + l_extra;
        if data_start + csize > bytes.len() {
            return Err(format!("truncated entry: {name}"));
        }
        let raw = &bytes[data_start..data_start + csize];
        let data = match method {
            0 => raw.to_vec(),
            8 => {
                let mut out = Vec::new();
                let mut dec = flate2::read::DeflateDecoder::new(raw);
                dec.read_to_end(&mut out)
                    .map_err(|e| format!("deflate: {e}"))?;
                out
            }
            m => return Err(format!("unsupported zip method {m}: {name}")),
        };
        if crc32fast::hash(&data) != crc {
            return Err(format!("crc mismatch: {name}"));
        }
        entries.push(ZipEntry { name, data });
        p += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// 测试/打包辅助：stored（不压缩）写 zip。
pub fn write_zip_stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut cd: Vec<u8> = Vec::new();
    let n = entries.len();
    for (name, data) in entries {
        let off = out.len() as u32;
        let crc = crc32fast::hash(data);
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0]); // version
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        cd.extend_from_slice(&0x02014b50u32.to_le_bytes());
        cd.extend_from_slice(&[20, 0, 20, 0]);
        cd.extend_from_slice(&0u16.to_le_bytes()); // flags
        cd.extend_from_slice(&0u16.to_le_bytes()); // method = 0 stored
        cd.extend_from_slice(&0u16.to_le_bytes()); // time
        cd.extend_from_slice(&0u16.to_le_bytes()); // date
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&off.to_le_bytes());
        cd.extend_from_slice(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(n as u16).to_le_bytes());
    out.extend_from_slice(&(n as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
