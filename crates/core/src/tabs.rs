//! 主視窗的分頁：順序，以及現在看的是哪一個。
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Tabs {
    order: Vec<String>,
    active: Option<String>,
}

impl Tabs {
    pub fn order(&self) -> &[String] {
        &self.order
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn contains(&self, label: &str) -> bool {
        self.order.iter().any(|l| l == label)
    }

    /// 新分頁放最後面並切過去；已經有的就只切過去。
    pub fn open(&mut self, label: &str) {
        if !self.contains(label) {
            self.order.push(label.into());
        }
        self.active = Some(label.into());
    }

    pub fn select(&mut self, label: &str) -> bool {
        let found = self.contains(label);
        if found {
            self.active = Some(label.into());
        }
        found
    }

    /// 關掉或移走一個分頁。原本正在看它的話，換到右邊那個，沒有右邊就換左邊。
    pub fn remove(&mut self, label: &str) -> bool {
        let Some(i) = self.order.iter().position(|l| l == label) else { return false };
        self.order.remove(i);
        if self.active.as_deref() == Some(label) {
            self.active = self.order.get(i).or(self.order.last()).cloned();
        }
        true
    }

    /// 下一個或上一個，到底就繞回去。
    pub fn neighbor(&self, forward: bool) -> Option<&str> {
        let n = self.order.len();
        let i = self.order.iter().position(|l| Some(l) == self.active.as_ref())?;
        Some(&self.order[if forward { (i + 1) % n } else { (i + n - 1) % n }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(list: &[&str]) -> Tabs {
        let mut t = Tabs::default();
        list.iter().for_each(|l| t.open(l));
        t
    }

    #[test]
    fn opens_at_the_end_and_never_twice() {
        let mut t = tabs(&["a", "b"]);
        assert_eq!(t.active(), Some("b"));
        t.open("a");
        assert_eq!((t.order().len(), t.active()), (2, Some("a")));
        assert!(!t.select("沒有這個"));
        assert_eq!(t.active(), Some("a"));
    }

    #[test]
    fn closing_moves_to_the_neighbor() {
        let mut t = tabs(&["a", "b", "c"]);
        t.select("b");
        assert!(t.remove("b"));
        assert_eq!(t.active(), Some("c"));
        t.remove("c");
        assert_eq!(t.active(), Some("a"));
        t.remove("a");
        assert_eq!(t, Tabs::default());
        assert!(!t.remove("a"));
        // 關掉背景分頁，不會動到正在看的
        let mut t = tabs(&["a", "b"]);
        t.remove("a");
        assert_eq!(t.active(), Some("b"));
    }

    #[test]
    fn steps_around() {
        let mut t = tabs(&["a", "b", "c"]);
        assert_eq!(t.neighbor(true), Some("a"));
        assert_eq!(t.neighbor(false), Some("b"));
        t.select("a");
        assert_eq!(t.neighbor(false), Some("c"));
        assert_eq!(Tabs::default().neighbor(true), None);
    }
}
