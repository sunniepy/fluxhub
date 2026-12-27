//! 依赖拓扑 / 冲突 / 环检测（内核 7 项之一）。
use crate::kernel::error::KernelError;
use std::collections::{HashMap, HashSet};

pub struct TopoGraph {
    deps: HashMap<String, Vec<String>>,
    conflicts: Vec<(String, String)>,
}

impl TopoGraph {
    pub fn new(deps: HashMap<String, Vec<String>>, conflicts: Vec<(String, String)>) -> Self {
        Self { deps, conflicts }
    }

    /// 缺失依赖 + 冲突对 + 环（DFS 三色标记）。返回 Kahn 拓扑序（被依赖者在前）。
    pub fn resolve_order(&self, present: &HashSet<String>) -> Result<Vec<String>, KernelError> {
        for id in self.deps.keys() {
            if !present.contains(id) {
                continue;
            }
            for d in &self.deps[id] {
                if !present.contains(d) {
                    return Err(KernelError::DependencyMissing(format!("{id} -> {d}")));
                }
            }
        }
        for (a, b) in &self.conflicts {
            if present.contains(a) && present.contains(b) {
                return Err(KernelError::Conflict(format!("{a} x {b}")));
            }
        }
        // 环检测（递归 DFS，三色标记）
        let mut state: HashMap<String, u8> = HashMap::new(); // 0=white 1=grey 2=black
        let mut post: Vec<String> = Vec::new();
        let mut roots: Vec<String> = self
            .deps
            .keys()
            .filter(|k| present.contains(*k))
            .cloned()
            .collect();
        roots.sort();
        for root in roots {
            self.dfs(&root, present, &mut state, &mut post)?;
        }
        post.reverse();
        Ok(post)
    }

    fn dfs(
        &self,
        node: &str,
        present: &HashSet<String>,
        state: &mut HashMap<String, u8>,
        post: &mut Vec<String>,
    ) -> Result<(), KernelError> {
        match state.get(node).copied().unwrap_or(0) {
            1 => return Err(KernelError::DependencyCycle),
            2 => return Ok(()),
            _ => {}
        }
        state.insert(node.into(), 1);
        for d in self.deps.get(node).into_iter().flatten() {
            if !present.contains(d) {
                continue;
            }
            self.dfs(d, present, state, post)?;
        }
        state.insert(node.into(), 2);
        post.push(node.into());
        Ok(())
    }
}
