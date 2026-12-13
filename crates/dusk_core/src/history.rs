use dusk_vfs::VfsUri;

/// Per-tab back/forward stack (SPEC §2.1, `Cmd+[` / `Cmd+]`).
#[derive(Debug, Clone, Default)]
pub struct NavHistory {
    back: Vec<VfsUri>,
    forward: Vec<VfsUri>,
}

const LIMIT: usize = 200;

impl NavHistory {
    /// Records a normal navigation away from `from`. Clears the forward stack.
    pub fn push(&mut self, from: VfsUri) {
        if self.back.last() != Some(&from) {
            self.back.push(from);
            if self.back.len() > LIMIT {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    pub fn go_back(&mut self, current: VfsUri) -> Option<VfsUri> {
        let target = self.back.pop()?;
        self.forward.push(current);
        Some(target)
    }

    pub fn go_forward(&mut self, current: VfsUri) -> Option<VfsUri> {
        let target = self.forward.pop()?;
        self.back.push(current);
        Some(target)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(p: &str) -> VfsUri {
        VfsUri::parse(p.as_bytes()).unwrap()
    }

    #[test]
    fn back_and_forward() {
        let mut h = NavHistory::default();
        h.push(u("/a"));
        h.push(u("/b"));
        assert_eq!(h.go_back(u("/c")), Some(u("/b")));
        assert_eq!(h.go_back(u("/b")), Some(u("/a")));
        assert_eq!(h.go_back(u("/a")), None);
        assert_eq!(h.go_forward(u("/a")), Some(u("/b")));
        h.push(u("/b"));
        assert!(!h.can_go_forward());
    }
}
