//! Process-local leases for edits. No mutex is held while running a CLI.
use crate::{bail, error::Result, proc};
use parking_lot::Mutex;
use std::{path::Path, sync::LazyLock};

static ACTIVE: LazyLock<Mutex<Vec<String>>> = LazyLock::new(Default::default);
#[derive(Debug)]
pub struct Lease(Vec<String>);

impl Lease {
    pub fn take(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Result<Self> {
        let mut keys = Vec::new();
        for p in paths {
            let path = p.as_ref();
            let key = std::fs::canonicalize(path)
                .map(proc::norm)
                .unwrap_or_else(|_| proc::norm(path));
            if !keys.contains(&key) {
                keys.push(key)
            }
        }
        let mut held = ACTIVE.lock();
        if keys.iter().any(|p| {
            held.iter()
                .any(|other| proc::inside(p, other) || proc::inside(other, p))
        }) {
            bail!("该工作树有写入或验证操作正在执行。请等待结束或选择另一棵工作树。")
        }
        held.extend(keys.iter().cloned());
        Ok(Self(keys))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        ACTIVE.lock().retain(|k| !self.0.contains(k));
    }
}

#[test]
fn shared_paths_exclude_writes_but_independent_roots_run_together() {
    let root = std::env::temp_dir().join(crate::store::new_id());
    let held = Lease::take([root.join("one")]).unwrap();
    assert!(Lease::take([root.join("one/src")]).is_err());
    assert!(Lease::take([root.join("one")]).is_err());
    let _other = Lease::take([root.join("two")]).unwrap();
    drop(held);
    assert!(Lease::take([root.join("one")]).is_ok());
}
