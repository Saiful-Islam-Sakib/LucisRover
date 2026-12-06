use std::path::{Path, PathBuf};

const LIMIT: usize = 200;

/// Back/forward navigation history for one view.
#[derive(Debug, Default, Clone)]
pub struct History {
    back: Vec<PathBuf>,
    current: Option<PathBuf>,
    forward: Vec<PathBuf>,
}

impl History {
    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    /// Records a new location. Returns false if it is already the current one.
    pub fn navigate(&mut self, path: PathBuf) -> bool {
        if self.current.as_ref() == Some(&path) {
            return false;
        }
        if let Some(cur) = self.current.replace(path) {
            self.back.push(cur);
            if self.back.len() > LIMIT {
                self.back.remove(0);
            }
        }
        self.forward.clear();
        true
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn go_back(&mut self) -> Option<&Path> {
        let prev = self.back.pop()?;
        if let Some(cur) = self.current.replace(prev) {
            self.forward.push(cur);
        }
        self.current()
    }

    pub fn go_forward(&mut self) -> Option<&Path> {
        let next = self.forward.pop()?;
        if let Some(cur) = self.current.replace(next) {
            self.back.push(cur);
        }
        self.current()
    }

    /// Most recent first.
    pub fn back_entries(&self) -> impl Iterator<Item = &Path> {
        self.back.iter().rev().map(PathBuf::as_path)
    }

    /// Nearest first.
    pub fn forward_entries(&self) -> impl Iterator<Item = &Path> {
        self.forward.iter().rev().map(PathBuf::as_path)
    }

    /// Jumps `steps` entries back (1 = previous).
    pub fn go_back_by(&mut self, steps: usize) -> Option<&Path> {
        for _ in 1..steps {
            self.go_back()?;
        }
        self.go_back()
    }

    pub fn go_forward_by(&mut self, steps: usize) -> Option<&Path> {
        for _ in 1..steps {
            self.go_forward()?;
        }
        self.go_forward()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn back_forward_and_branching() {
        let mut h = History::default();
        h.navigate(p("a"));
        h.navigate(p("b"));
        h.navigate(p("c"));
        assert!(!h.navigate(p("c")));
        assert_eq!(h.go_back(), Some(Path::new("b")));
        assert_eq!(h.go_back(), Some(Path::new("a")));
        assert_eq!(h.go_back(), None);
        assert_eq!(h.go_forward(), Some(Path::new("b")));
        h.navigate(p("d"));
        assert!(!h.can_go_forward());
        assert_eq!(
            h.back_entries().collect::<Vec<_>>(),
            [Path::new("b"), Path::new("a")]
        );
        assert_eq!(h.go_back_by(2), Some(Path::new("a")));
        assert_eq!(
            h.forward_entries().collect::<Vec<_>>(),
            [Path::new("b"), Path::new("d")]
        );
    }
}
