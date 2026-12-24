//! Start menu Pinned Start Apps and Pinned Groups: pure data model, indented plain-text persistence,
//! and grid drop-zone classification. Kept free of Windows APIs so it compiles and tests on any host
//! (`rustc --test plugins/topbar/tests/start_pins.rs`).

use std::collections::HashSet;

const DEFAULT_GROUP_NAME: &str = "New group";

/// Whether Start's pinned page is enabled (0 is the unset/default value).
pub fn pins_page_on(setting: u32) -> bool {
    setting == 0
}

/// Number of pins included in Start's layout for the current setting and search state.
pub fn visible_pin_count(setting: u32, query_empty: bool, pin_count: usize) -> usize {
    if pins_page_on(setting) && query_empty { pin_count } else { 0 }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartItem {
    App(String),
    Group { name: String, apps: Vec<String> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinLayout {
    pub items: Vec<StartItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAction {
    Reorder(usize),
    StackOn(usize),
}

fn sanitize_group_name(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !matches!(c, '\r' | '\n' | '[' | ']'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitize_group_name_or_default(raw: &str, default_group_name: &str) -> String {
    let clean = sanitize_group_name(raw);
    if !clean.is_empty() {
        return clean;
    }
    let fallback = sanitize_group_name(default_group_name);
    if fallback.is_empty() { DEFAULT_GROUP_NAME.to_string() } else { fallback }
}

fn flush_group(items: &mut Vec<StartItem>, pending: &mut Option<(String, Vec<String>)>) {
    if let Some((name, mut apps)) = pending.take() {
        match apps.len() {
            0 => {}
            1 => items.push(StartItem::App(apps.remove(0))),
            _ => items.push(StartItem::Group { name, apps }),
        }
    }
}

impl PinLayout {
    /// Parses `%APPDATA%\topbar-start.txt`. Top-level paths are unindented; Pinned Groups start with
    /// `[Group Name]` at column 0 followed by 2-space indented member paths. Enforces case-insensitive
    /// uniqueness (first occurrence wins) and normalizes 0-item and 1-item groups.
    #[allow(dead_code)]
    pub fn parse(text: &str) -> Self {
        Self::parse_with_default(text, DEFAULT_GROUP_NAME)
    }

    pub fn parse_with_default(text: &str, default_group_name: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut pending: Option<(String, Vec<String>)> = None;

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !line.starts_with([' ', '\t']) {
                flush_group(&mut items, &mut pending);
                if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                    pending = Some((sanitize_group_name_or_default(inner, default_group_name), Vec::new()));
                } else if seen.insert(trimmed.to_lowercase()) {
                    items.push(StartItem::App(trimmed.to_string()));
                }
            } else if seen.insert(trimmed.to_lowercase()) {
                if let Some((_, apps)) = &mut pending {
                    apps.push(trimmed.to_string());
                } else {
                    // Orphan indented line without a header falls back to a top-level app.
                    items.push(StartItem::App(trimmed.to_string()));
                }
            }
        }
        flush_group(&mut items, &mut pending);
        Self { items }
    }

    pub fn serialize(&self) -> String {
        let mut lines = Vec::new();
        for item in &self.items {
            match item {
                StartItem::App(path) => {
                    let trimmed = path.trim();
                    if !trimmed.is_empty() {
                        lines.push(trimmed.to_string());
                    }
                }
                StartItem::Group { name, apps } => {
                    let clean_apps: Vec<&str> = apps.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
                    match clean_apps.len() {
                        0 => {}
                        1 => lines.push(clean_apps[0].to_string()),
                        _ => {
                            lines.push(format!("[{}]", sanitize_group_name_or_default(name, DEFAULT_GROUP_NAME)));
                            for app in clean_apps {
                                lines.push(format!("  {app}"));
                            }
                        }
                    }
                }
            }
        }
        lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn contains(&self, path: &str) -> bool {
        let target = path.trim().to_lowercase();
        if target.is_empty() {
            return false;
        }
        self.items.iter().any(|item| match item {
            StartItem::App(p) => p.to_lowercase() == target,
            StartItem::Group { apps, .. } => apps.iter().any(|p| p.to_lowercase() == target),
        })
    }

    pub fn all_paths(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for item in &self.items {
            match item {
                StartItem::App(p) => out.push(p.as_str()),
                StartItem::Group { apps, .. } => out.extend(apps.iter().map(String::as_str)),
            }
        }
        out
    }

    pub fn pin(&mut self, path: &str) -> bool {
        let trimmed = path.trim();
        if trimmed.is_empty() || trimmed.contains(['\r', '\n']) || self.contains(trimmed) {
            return false;
        }
        self.items.push(StartItem::App(trimmed.to_string()));
        true
    }

    pub fn unpin(&mut self, path: &str) -> bool {
        let target = path.trim().to_lowercase();
        if target.is_empty() {
            return false;
        }
        for idx in 0..self.items.len() {
            match &mut self.items[idx] {
                StartItem::App(p) if p.to_lowercase() == target => {
                    self.items.remove(idx);
                    return true;
                }
                StartItem::Group { apps, .. } => {
                    if let Some(pos) = apps.iter().position(|p| p.to_lowercase() == target) {
                        apps.remove(pos);
                        match apps.len() {
                            0 => {
                                self.items.remove(idx);
                            }
                            1 => {
                                let sole = apps.remove(0);
                                self.items[idx] = StartItem::App(sole);
                            }
                            _ => {}
                        }
                        return true;
                    }
                }
                StartItem::App(_) => {}
            }
        }
        false
    }

    pub fn toggle(&mut self, path: &str) -> bool {
        if self.unpin(path) { false } else { self.pin(path) }
    }

    pub fn reorder_top(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        true
    }

    pub fn drop_on_top(&mut self, from: usize, target: usize, default_group_name: &str) -> Option<usize> {
        if from >= self.items.len() || target >= self.items.len() || from == target {
            return None;
        }
        if matches!(self.items[from], StartItem::Group { .. }) {
            return None;
        }
        let StartItem::App(dragged) = self.items.remove(from) else {
            return None;
        };
        let adj_target = if from < target { target - 1 } else { target };
        match &mut self.items[adj_target] {
            StartItem::App(existing) => {
                let target_app = std::mem::take(existing);
                self.items[adj_target] = StartItem::Group {
                    name: sanitize_group_name_or_default(default_group_name, DEFAULT_GROUP_NAME),
                    apps: vec![target_app, dragged],
                };
            }
            StartItem::Group { apps, .. } => {
                apps.push(dragged);
            }
        }
        Some(adj_target)
    }

    pub fn rename_group(&mut self, group_idx: usize, new_name: &str) -> bool {
        let clean = sanitize_group_name(new_name);
        if clean.is_empty() {
            return false;
        }
        match self.items.get_mut(group_idx) {
            Some(StartItem::Group { name, .. }) => {
                *name = clean;
                true
            }
            _ => false,
        }
    }

    pub fn reorder_in_group(&mut self, group_idx: usize, from: usize, to: usize) -> bool {
        let Some(StartItem::Group { apps, .. }) = self.items.get_mut(group_idx) else {
            return false;
        };
        if from >= apps.len() || to >= apps.len() || from == to {
            return false;
        }
        let app = apps.remove(from);
        apps.insert(to, app);
        true
    }

    pub fn ungroup_item(&mut self, group_idx: usize, member_idx: usize, insert_at: Option<usize>) -> bool {
        let member = match self.items.get_mut(group_idx) {
            Some(StartItem::Group { apps, .. }) if member_idx < apps.len() => apps.remove(member_idx),
            _ => return false,
        };
        let remaining = match &self.items[group_idx] {
            StartItem::Group { apps, .. } => apps.len(),
            StartItem::App(_) => 0,
        };
        let default_pos = match remaining {
            0 => {
                self.items.remove(group_idx);
                group_idx
            }
            1 => {
                if let StartItem::Group { apps, .. } = &mut self.items[group_idx] {
                    let sole = apps.remove(0);
                    self.items[group_idx] = StartItem::App(sole);
                }
                group_idx + 1
            }
            _ => group_idx + 1,
        };
        let pos = insert_at.unwrap_or(default_pos).min(self.items.len());
        self.items.insert(pos, StartItem::App(member));
        true
    }
}

pub const fn reorder_index(from: usize, target: usize, rel_x: i32, cell_w: i32) -> usize {
    if from == target || cell_w <= 0 {
        return target;
    }
    if rel_x < cell_w / 2 {
        if from < target { target - 1 } else { target }
    } else if from <= target {
        target
    } else {
        target + 1
    }
}

pub const fn classify_drop(dragged_is_group: bool, from: usize, target: usize, rel_x: i32, cell_w: i32) -> DropAction {
    if from == target || cell_w <= 0 {
        return DropAction::Reorder(target);
    }
    if !dragged_is_group {
        let lo = cell_w * 7 / 25;
        let hi = cell_w * 18 / 25;
        if rel_x >= lo && rel_x <= hi {
            return DropAction::StackOn(target);
        }
    }
    DropAction::Reorder(reorder_index(from, target, rel_x, cell_w))
}
