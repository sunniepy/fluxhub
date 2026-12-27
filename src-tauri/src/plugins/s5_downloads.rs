//! S5-B 三下载 provider：MDM（静态直链/分片）· FluxDown（HLS/AES-128/合并）·
//! gallery-dl（图站图集/站点正则）。
//!
//! 遵循 S4-F 先例：插件只描述「要跑哪个二进制 + 什么参数」，真正 spawn / HTTP 由
//! 壳体注入的 [`DownloadTransport`] 执行。本机未安装这些引擎时 `ping` 明确报
//! `MissingBinary`、`submit` 拒绝建任务 —— 绝不伪造下载成功或进度。
use crate::kernel::error::KernelError;
use crate::kernel::manifest::Manifest;
use crate::kernel::registry::{Host, Plugin};
use crate::seam::download::{
    DownloadBrand, DownloadCommand, DownloadError, DownloadProvider, DownloadReply,
    DownloadRequest, DownloadTransport, Probe, TaskSnapshot,
};
use crate::seam::TaskState;
use std::any::Any;
use std::collections::HashMap;

pub const MDM_MANIFEST: &str = include_str!("../../../plugins/acme.mdm/flux.plugin.json");
pub const FLUXDOWN_MANIFEST: &str = include_str!("../../../plugins/acme.fluxdown/flux.plugin.json");
pub const GALLERY_MANIFEST: &str =
    include_str!("../../../plugins/acme.gallery-dl/flux.plugin.json");

/// 外部引擎二进制名（探测与 spawn 用；可用 config 覆盖，这里给默认值）。
pub const MDM_BINARY: &str = "mdm";
pub const FLUXDOWN_BINARY: &str = "fluxdown";
pub const GALLERY_BINARY: &str = "gallery-dl";

#[derive(Debug, Clone)]
struct DownloadTask {
    id: String,
    /// 原请求随任务留存：鉴权头/Cookie 随任务持久化，重试自动携带（§4.10.1）。
    req: DownloadRequest,
    state: TaskState,
    percent: f64,
    speed_bps: u64,
    error: Option<String>,
}

impl DownloadTask {
    fn snapshot(&self) -> TaskSnapshot {
        TaskSnapshot {
            inner_id: self.id.clone(),
            state: self.state,
            percent: self.percent,
            speed_bps: self.speed_bps,
            error: self.error.clone(),
        }
    }
}

/// 参数化外部下载引擎：manifest + brand + 二进制名决定一个 provider。
pub struct ExternalDownload {
    manifest: Manifest,
    brand: DownloadBrand,
    binary: String,
    tasks: HashMap<String, DownloadTask>,
    seq: u64,
}

impl ExternalDownload {
    /// MDM：静态 mp4 / 直链，分片与断点续传。
    pub fn mdm() -> Self {
        Self::new(MDM_MANIFEST, DownloadBrand::Mdm, MDM_BINARY)
    }

    /// FluxDown：HLS / AES-128 / 分片合并 / 直播录制 / BT 磁力。
    pub fn fluxdown() -> Self {
        Self::new(FLUXDOWN_MANIFEST, DownloadBrand::FluxDown, FLUXDOWN_BINARY)
    }

    /// gallery-dl：图站 / 漫画 / 图集，命中站点正则（选路在 [`crate::seam::download::select_brand`]）。
    pub fn gallery_dl() -> Self {
        Self::new(GALLERY_MANIFEST, DownloadBrand::GalleryDl, GALLERY_BINARY)
    }

    fn new(manifest_json: &str, brand: DownloadBrand, binary: &str) -> Self {
        Self {
            manifest: serde_json::from_str(manifest_json).expect("download provider manifest"),
            brand,
            binary: binary.into(),
            tasks: HashMap::new(),
            seq: 0,
        }
    }

    pub fn brand(&self) -> DownloadBrand {
        self.brand
    }

    /// 二进制名（配置/测试可读）。
    pub fn binary(&self) -> &str {
        &self.binary
    }

    /// 用 config 覆盖默认二进制路径（如 Windows 上的 mdm.exe）。
    pub fn set_binary(&mut self, path: impl Into<String>) {
        self.binary = path.into();
    }

    /// 把请求编码为命令行参数。headers/Cookie 逐条随任务传出，重试时自动携带。
    pub fn spawn_args(req: &DownloadRequest, save_path: &str) -> Vec<String> {
        let mut args = vec![req.url.clone(), "--output".into(), save_path.into()];
        let mut headers: Vec<(&str, &str)> = req
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        headers.sort_by_key(|(k, _)| *k);
        for (k, v) in headers {
            args.push("--header".into());
            args.push(format!("{k}: {v}"));
        }
        args
    }

    /// 进度注入（壳体从外部进程 stdout 解析后回调）。只有 Running 任务接受推进。
    pub fn update_progress(
        &mut self,
        id: &str,
        percent: f64,
        speed_bps: u64,
        error: Option<String>,
    ) -> bool {
        if let Some(t) = self.tasks.get_mut(id) {
            if t.state != TaskState::Running {
                return false;
            }
            t.percent = percent.clamp(0.0, 100.0);
            t.speed_bps = speed_bps;
            t.error = error;
            if t.percent >= 100.0 {
                t.state = TaskState::Done;
            }
            return true;
        }
        false
    }

    /// 任务留存的原请求（供持久化/重试读取 headers/Cookie）。
    pub fn request_of(&self, id: &str) -> Option<&DownloadRequest> {
        self.tasks.get(id).map(|t| &t.req)
    }
}

impl DownloadProvider for ExternalDownload {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn brand(&self) -> DownloadBrand {
        self.brand
    }

    fn ping(&mut self, t: &mut dyn DownloadTransport) -> Result<Probe, DownloadError> {
        match t.execute(&DownloadCommand::Probe {
            binary: self.binary.clone(),
        })? {
            DownloadReply::Probe(p) if p.available => Ok(p),
            DownloadReply::Probe(_) => Err(DownloadError::MissingBinary(self.binary.clone())),
            _ => Err(DownloadError::Io("probe returned unexpected reply".into())),
        }
    }

    fn submit(
        &mut self,
        t: &mut dyn DownloadTransport,
        req: &DownloadRequest,
    ) -> Result<String, DownloadError> {
        // 先探测：引擎不可用时不建任务、不伪造进度。
        self.ping(t)?;
        if req.url.trim().is_empty() || req.save_path.trim().is_empty() {
            return Err(DownloadError::InvalidRequest(
                "empty url or save_path".into(),
            ));
        }
        let args = Self::spawn_args(req, &req.save_path);
        let pid = match t.execute(&DownloadCommand::Spawn {
            program: self.binary.clone(),
            args,
        })? {
            DownloadReply::Spawned { pid } => pid,
            _ => return Err(DownloadError::Io("spawn returned unexpected reply".into())),
        };
        self.seq += 1;
        let id = format!(
            "{}-{:04}",
            self.brand.as_str(),
            u64::from(pid).max(self.seq)
        );
        let task = DownloadTask {
            id: id.clone(),
            req: req.clone(),
            state: TaskState::Running,
            percent: 0.0,
            speed_bps: 0,
            error: None,
        };
        self.tasks.insert(id.clone(), task);
        Ok(id)
    }

    fn pause(&mut self, inner_id: &str) -> Result<(), DownloadError> {
        match self.tasks.get_mut(inner_id) {
            Some(t) if t.state == TaskState::Running => {
                t.state = TaskState::Paused;
                Ok(())
            }
            Some(_) => Err(DownloadError::InvalidRequest(format!(
                "{inner_id}: not running"
            ))),
            None => Err(DownloadError::InvalidRequest(format!(
                "{inner_id}: no such task"
            ))),
        }
    }

    fn resume(&mut self, inner_id: &str) -> Result<(), DownloadError> {
        match self.tasks.get_mut(inner_id) {
            Some(t) if t.state == TaskState::Paused => {
                t.state = TaskState::Running;
                Ok(())
            }
            Some(_) => Err(DownloadError::InvalidRequest(format!(
                "{inner_id}: not paused"
            ))),
            None => Err(DownloadError::InvalidRequest(format!(
                "{inner_id}: no such task"
            ))),
        }
    }

    fn cancel(&mut self, inner_id: &str) -> Result<(), DownloadError> {
        match self.tasks.get_mut(inner_id) {
            Some(t) => {
                t.state = TaskState::Cancelled;
                Ok(())
            }
            None => Err(DownloadError::InvalidRequest(format!(
                "{inner_id}: no such task"
            ))),
        }
    }

    fn list(&self) -> Vec<TaskSnapshot> {
        let mut v: Vec<_> = self.tasks.values().map(DownloadTask::snapshot).collect();
        v.sort_by(|a, b| a.inner_id.cmp(&b.inner_id));
        v
    }
}

impl Plugin for ExternalDownload {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn on_enable(&mut self, host: &mut Host) -> Result<(), KernelError> {
        host.events.emit(
            &self.manifest.id,
            "download:ready",
            serde_json::json!({ "engine": self.brand.as_str(), "binary": self.binary }),
        );
        Ok(())
    }

    fn on_disable(&mut self, _host: &mut Host) -> Result<(), KernelError> {
        self.tasks.clear();
        Ok(())
    }

    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 能力探测桩：声明哪些二进制可用，并记录 spawn 参数。
    #[derive(Default)]
    struct Stub {
        available: Vec<String>,
        spawned: Vec<(String, Vec<String>)>,
        pid: u32,
    }

    impl Stub {
        fn with(binary: &str) -> Self {
            Self {
                available: vec![binary.into()],
                spawned: Vec::new(),
                pid: 4242,
            }
        }
    }

    impl DownloadTransport for Stub {
        fn execute(&mut self, cmd: &DownloadCommand) -> Result<DownloadReply, DownloadError> {
            match cmd {
                DownloadCommand::Probe { binary } => {
                    let ok = self.available.contains(binary);
                    Ok(DownloadReply::Probe(if ok {
                        Probe::available("1.0.0")
                    } else {
                        Probe::missing()
                    }))
                }
                DownloadCommand::Spawn { program, args } => {
                    self.spawned.push((program.clone(), args.clone()));
                    self.pid += 1;
                    Ok(DownloadReply::Spawned { pid: self.pid })
                }
                DownloadCommand::Head { .. } => Ok(DownloadReply::Head {
                    status: 200,
                    content_length: Some(1024),
                }),
            }
        }
    }

    #[test]
    fn manifests_are_valid_and_distinct() {
        let p = vec![
            ExternalDownload::mdm(),
            ExternalDownload::fluxdown(),
            ExternalDownload::gallery_dl(),
        ];
        let ids: Vec<_> = p.iter().map(|x| x.manifest().id.clone()).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.iter().all(|id| id.starts_with("com.acme.")));
        let brands: Vec<_> = p.iter().map(|x| x.brand()).collect();
        assert_eq!(
            brands,
            vec![
                DownloadBrand::Mdm,
                DownloadBrand::FluxDown,
                DownloadBrand::GalleryDl
            ]
        );
    }

    #[test]
    fn missing_binary_refuses_submit() {
        let mut stub = Stub::default(); // 无任何可用二进制
        let mut p = ExternalDownload::mdm();
        assert_eq!(
            p.ping(&mut stub),
            Err(DownloadError::MissingBinary(MDM_BINARY.into()))
        );
        let req = DownloadRequest::new("https://x/a.mp4", "/tmp/a.mp4");
        assert_eq!(
            p.submit(&mut stub, &req),
            Err(DownloadError::MissingBinary(MDM_BINARY.into()))
        );
        assert!(p.list().is_empty(), "探测失败不得留下幽灵任务");
    }

    #[test]
    fn submit_carries_headers_and_manages_state() {
        let mut stub = Stub::with(MDM_BINARY);
        let mut p = ExternalDownload::mdm();
        let req = DownloadRequest::new("https://x/a.mp4", "/tmp/a.mp4")
            .with_header("Cookie", "sid=abc")
            .with_header("Authorization", "Bearer t");
        let id = p.submit(&mut stub, &req).expect("engine available");
        assert_eq!(p.list().len(), 1);
        assert_eq!(p.request_of(&id).unwrap().headers.len(), 2);

        // spawn 参数包含 url / output / 两条 header（排序后 Cookie < Authorization? A < C）
        let (program, args) = &stub.spawned[0];
        assert_eq!(program, MDM_BINARY);
        assert!(args.contains(&"https://x/a.mp4".to_string()));
        assert!(args.contains(&"--output".to_string()));
        assert!(args.iter().any(|a| a.contains("sid=abc")));

        assert!(p.pause(&id).is_ok());
        assert_eq!(p.list()[0].state, TaskState::Paused);
        assert!(p.resume(&id).is_ok());
        assert!(p.update_progress(&id, 60.0, 2048, None));
        assert_eq!(p.list()[0].percent, 60.0);
        assert_eq!(p.list()[0].speed_bps, 2048);
        assert!(p.update_progress(&id, 100.0, 0, None));
        assert_eq!(p.list()[0].state, TaskState::Done);
        assert!(p.cancel(&id).is_ok());
        assert_eq!(p.list()[0].state, TaskState::Cancelled);
    }

    #[test]
    fn progress_rejected_when_paused() {
        let mut stub = Stub::with(GALLERY_BINARY);
        let mut p = ExternalDownload::gallery_dl();
        let id = p
            .submit(
                &mut stub,
                &DownloadRequest::new("https://x/img", "/tmp/img"),
            )
            .unwrap();
        p.pause(&id).unwrap();
        assert!(!p.update_progress(&id, 50.0, 100, None));
    }
}
