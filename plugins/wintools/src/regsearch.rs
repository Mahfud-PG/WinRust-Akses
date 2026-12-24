//! Depth-first search through keys, value names and data; it keeps its place, so "find next" goes on.
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub struct Search {
    stack: Vec<String>,          // keys still to visit, next one last
    values: Vec<(String, String)>, // (key, value) matches of the last visited key not handed out yet
    needle: String,
}

/// (key path, value name if the match is a value).
pub type Hit = (String, Option<String>);

impl Search {
    /// `stack`: the keys to walk, the first one to visit last.
    pub fn new(needle: &str, stack: Vec<String>) -> Self {
        Search { stack, needle: needle.to_lowercase(), ..Default::default() }
    }

    /// `subkeys` and `values` (name, shown data) read one key. None = end of the registry or cancelled.
    pub fn step(&mut self, subkeys: impl Fn(&str) -> Vec<String>, values: impl Fn(&str) -> Vec<(String, String)>, stop: &AtomicBool) -> Option<Hit> {
        loop {
            if let Some((key, name)) = self.values.pop() {
                return Some((key, Some(name)));
            }
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let path = self.stack.pop()?;
            let mut children = subkeys(&path);
            children.sort_by_key(|n| n.to_lowercase());
            self.stack.extend(children.iter().rev().map(|c| format!("{path}\\{c}")));
            let mut found: Vec<(String, String)> = values(&path)
                .into_iter()
                .filter(|(n, d)| n.to_lowercase().contains(&self.needle) || d.to_lowercase().contains(&self.needle))
                .map(|(n, _)| (path.clone(), n))
                .collect();
            found.sort_by_key(|f| std::cmp::Reverse(f.1.to_lowercase()));
            self.values = found;
            if path.rsplit('\\').next().is_some_and(|n| n.to_lowercase().contains(&self.needle)) {
                return Some((path, None));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_keys_then_values_in_order() {
        let keys = |p: &str| match p {
            "R" => vec!["b".to_string(), "hit".to_string()],
            "R\\b" => vec!["HIT2".to_string()],
            _ => vec![],
        };
        let values = |p: &str| if p == "R\\b" { vec![("x".to_string(), "a hit here".to_string()), ("no".into(), "".into())] } else { vec![] };
        let mut s = Search::new("hit", vec!["R".into()]);
        let stop = AtomicBool::new(false);
        let mut all = vec![];
        while let Some(h) = s.step(keys, values, &stop) {
            all.push(h);
        }
        assert_eq!(all, [("R\\b".to_string(), Some("x".to_string())), ("R\\b\\HIT2".to_string(), None), ("R\\hit".to_string(), None)]);
    }
}
