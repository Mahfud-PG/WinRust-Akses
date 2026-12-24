//! topbar: detects and caches snapped window groups per monitor from visible DWM frame bounds.
//! Pure geometry functions use `[i32; 4]` (`[left, top, right, bottom]`) so they compile and test without Win32 UI.

use super::*;

#[derive(Clone, Copy)]
pub(crate) struct SnapMember {
    pub hwnd: HWND,
    pub rect: RECT,
}

#[derive(Clone)]
pub(crate) struct SnapGroup {
    pub monitor: isize,
    pub work: RECT,
    pub members: Vec<SnapMember>,
}

thread_local! {
    static SNAP_GROUPS: RefCell<Vec<SnapGroup>> = const { RefCell::new(Vec::new()) };
}

fn rect_to_arr(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

fn arr_to_rect(a: [i32; 4]) -> RECT {
    RECT { left: a[0], top: a[1], right: a[2], bottom: a[3] }
}

fn width(r: [i32; 4]) -> i64 {
    i64::from(r[2]).saturating_sub(i64::from(r[0])).max(0)
}

fn height(r: [i32; 4]) -> i64 {
    i64::from(r[3]).saturating_sub(i64::from(r[1])).max(0)
}

fn area(r: [i32; 4]) -> i64 {
    width(r).saturating_mul(height(r))
}

fn intersect(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn clamp_to(r: [i32; 4], bounds: [i32; 4]) -> [i32; 4] {
    intersect(r, bounds)
}

fn union_area(rects: &[[i32; 4]]) -> i64 {
    if rects.is_empty() {
        return 0;
    }
    let mut xs: Vec<i32> = Vec::with_capacity(rects.len() * 2);
    let mut ys: Vec<i32> = Vec::with_capacity(rects.len() * 2);
    for r in rects {
        if width(*r) > 0 && height(*r) > 0 {
            xs.push(r[0]);
            xs.push(r[2]);
            ys.push(r[1]);
            ys.push(r[3]);
        }
    }
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    let mut total = 0i64;
    for xi in 0..xs.len().saturating_sub(1) {
        let (x0, x1) = (xs[xi], xs[xi + 1]);
        let dx = i64::from(x1) - i64::from(x0);
        for yi in 0..ys.len().saturating_sub(1) {
            let (y0, y1) = (ys[yi], ys[yi + 1]);
            if rects.iter().any(|r| r[0] <= x0 && r[2] >= x1 && r[1] <= y0 && r[3] >= y1) {
                total = total.saturating_add(dx.saturating_mul(i64::from(y1) - i64::from(y0)));
            }
        }
    }
    total
}

fn near(a: i32, b: i32, tol: i32) -> bool {
    (i64::from(a) - i64::from(b)).abs() <= i64::from(tol)
}

fn overlaps_range(a0: i32, a1: i32, b0: i32, b1: i32, tol: i32) -> bool {
    i64::from(a1.min(b1)) - i64::from(a0.max(b0)) > -i64::from(tol)
}

/// Counts how many of `r`'s 4 edges sit flush against `work` or against the opposite edge of another member within `tol`.
fn touching_edges(idx: usize, members: &[(usize, [i32; 4])], work: [i32; 4], tol: i32) -> u8 {
    let r = members[idx].1;
    let mut count = 0u8;
    // Left edge touches work.left or another member's right edge with overlapping vertical span.
    if near(r[0], work[0], tol)
        || members.iter().enumerate().any(|(j, (_, o))| j != idx && near(r[0], o[2], tol) && overlaps_range(r[1], r[3], o[1], o[3], tol))
    {
        count += 1;
    }
    // Right edge touches work.right or another member's left edge.
    if near(r[2], work[2], tol)
        || members.iter().enumerate().any(|(j, (_, o))| j != idx && near(r[2], o[0], tol) && overlaps_range(r[1], r[3], o[1], o[3], tol))
    {
        count += 1;
    }
    // Top edge touches work.top or another member's bottom edge with overlapping horizontal span.
    if near(r[1], work[1], tol)
        || members.iter().enumerate().any(|(j, (_, o))| j != idx && near(r[1], o[3], tol) && overlaps_range(r[0], r[2], o[0], o[2], tol))
    {
        count += 1;
    }
    // Bottom edge touches work.bottom or another member's top edge.
    if near(r[3], work[3], tol)
        || members.iter().enumerate().any(|(j, (_, o))| j != idx && near(r[3], o[1], tol) && overlaps_range(r[0], r[2], o[0], o[2], tol))
    {
        count += 1;
    }
    count
}

fn tile_eligible(r: [i32; 4], work: [i32; 4], work_area: i64, tol: i32) -> bool {
    if width(r) <= 0 || height(r) <= 0 {
        return false;
    }
    let tol64 = i64::from(tol);
    if i64::from(r[0]) < i64::from(work[0]) - tol64
        || i64::from(r[1]) < i64::from(work[1]) - tol64
        || i64::from(r[2]) > i64::from(work[2]) + tol64
        || i64::from(r[3]) > i64::from(work[3]) + tol64
    {
        return false;
    }
    let a = area(clamp_to(r, work));
    // Reject tiny dialogs (< 8%) and full-work-area windows (>= 85%).
    a.saturating_mul(100) >= work_area.saturating_mul(8) && a.saturating_mul(100) < work_area.saturating_mul(85)
}

fn compatible(a: [i32; 4], b: [i32; 4], work: [i32; 4], tol: i32) -> bool {
    let ca = clamp_to(a, work);
    let cb = clamp_to(b, work);
    let inter = intersect(ca, cb);
    let iw = width(inter);
    let ih = height(inter);
    if iw == 0 || ih == 0 {
        return true;
    }
    let ia = iw.saturating_mul(ih);
    let min_area = area(ca).min(area(cb));
    if min_area <= 0 {
        return false;
    }
    ia.saturating_mul(100) <= min_area.saturating_mul(4) && iw.min(ih) <= i64::from(tol)
}

fn work_edges_touching(r: [i32; 4], work: [i32; 4], tol: i32) -> u8 {
    u8::from(near(r[0], work[0], tol))
        + u8::from(near(r[1], work[1], tol))
        + u8::from(near(r[2], work[2], tol))
        + u8::from(near(r[3], work[3], tol))
}

fn flush_neighbors(a: [i32; 4], b: [i32; 4], tol: i32) -> bool {
    let min_h = height(a).min(height(b));
    let v_ov = i64::from(a[3].min(b[3])).saturating_sub(i64::from(a[1].max(b[1]))).max(0);
    if (near(a[2], b[0], tol) || near(b[2], a[0], tol)) && min_h > 0 && v_ov.saturating_mul(2) >= min_h {
        return true;
    }
    let min_w = width(a).min(width(b));
    let h_ov = i64::from(a[2].min(b[2])).saturating_sub(i64::from(a[0].max(b[0]))).max(0);
    (near(a[3], b[1], tol) || near(b[3], a[1], tol)) && min_w > 0 && h_ov.saturating_mul(2) >= min_w
}

fn is_connected(members: &[(usize, [i32; 4])], tol: i32) -> bool {
    if members.is_empty() {
        return false;
    }
    let mut seen = vec![false; members.len()];
    let mut stack = vec![0usize];
    seen[0] = true;
    while let Some(i) = stack.pop() {
        for j in 0..members.len() {
            if !seen[j] && flush_neighbors(members[i].1, members[j].1, tol) {
                seen[j] = true;
                stack.push(j);
            }
        }
    }
    seen.into_iter().all(|v| v)
}

fn validate_group(members: &[(usize, [i32; 4])], work: [i32; 4], work_area: i64, tol: i32) -> bool {
    if members.len() < 2 {
        return false;
    }
    let clamped: Vec<[i32; 4]> = members.iter().map(|&(_, r)| clamp_to(r, work)).collect();
    let covered = union_area(&clamped);
    let bbox = clamped.iter().fold(clamped[0], |b, r| [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])]);
    let tol64 = i64::from(tol);
    let full_width = i64::from(bbox[0]) <= i64::from(work[0]) + tol64 && i64::from(bbox[2]) >= i64::from(work[2]) - tol64;
    let full_height = i64::from(bbox[1]) <= i64::from(work[1]) + tol64 && i64::from(bbox[3]) >= i64::from(work[3]) - tol64;

    // Full tiling: covers >= 80% of the work area, spans both axes, every member touches >= 2 edges.
    let full_tiling = covered.saturating_mul(100) >= work_area.saturating_mul(80)
        && full_width
        && full_height
        && (0..members.len()).all(|k| touching_edges(k, members, work, tol) >= 2);
    if full_tiling {
        return true;
    }

    // Partial snap group (e.g. 2 of 3 columns on an ultrawide, 2 of 4 quadrants, or 1+1 of a 1+2 split):
    // covers >= 45% of the work area, spans at least one full axis, every member is anchored to >= 2 work edges,
    // and all members form one connected flush cluster.
    covered.saturating_mul(100) >= work_area.saturating_mul(45)
        && (full_width || full_height)
        && members.iter().all(|&(_, r)| work_edges_touching(r, work, tol) >= 2)
        && is_connected(members, tol)
}

fn build_group(anchor: usize, tiles: &[(usize, [i32; 4])], candidates: &[usize], work: [i32; 4], tol: i32) -> (Vec<usize>, Vec<(usize, [i32; 4])>) {
    let mut indices = vec![anchor];
    let mut members = vec![tiles[anchor]];
    for &j in candidates {
        if j == anchor {
            continue;
        }
        let cand = tiles[j];
        if members.iter().all(|&(_, m)| compatible(m, cand.1, work, tol)) {
            indices.push(j);
            members.push(cand);
        }
    }
    (indices, members)
}

/// Detects non-overlapping snapped window groups from top-to-bottom Z-order `tiles` on one monitor.
/// Each returned group is sorted left-to-right, then top-to-bottom.
pub(crate) fn detect_groups(work: [i32; 4], tiles: &[(usize, [i32; 4])], tol: i32) -> Vec<Vec<(usize, [i32; 4])>> {
    let tol = tol.max(0);
    let work_area = area(work);
    if work_area <= 0 || tiles.len() < 2 {
        return Vec::new();
    }
    let eligible: Vec<bool> = tiles.iter().map(|&(_, r)| tile_eligible(r, work, work_area, tol)).collect();
    let mut assigned = vec![false; tiles.len()];
    let mut groups = Vec::new();
    for i in 0..tiles.len() {
        if assigned[i] || !eligible[i] {
            continue;
        }
        // First pass: greedy in Z-order (preserves topmost pairing for stacked snap groups).
        let z_cands: Vec<usize> = ((i + 1)..tiles.len()).filter(|&j| !assigned[j] && eligible[j]).collect();
        let (mut indices, mut members) = build_group(i, tiles, &z_cands, work, tol);
        if !validate_group(&members, work, work_area, tol) {
            // Second pass: prefer work-edge-aligned tiles, largest first, so a floating background window
            // sandwiched in Z-order cannot block a snapped window from pairing with its partner.
            let mut snap_cands: Vec<usize> = ((i + 1)..tiles.len())
                .filter(|&j| !assigned[j] && eligible[j] && work_edges_touching(tiles[j].1, work, tol) >= 2)
                .collect();
            snap_cands.sort_by_key(|&j| (std::cmp::Reverse(area(clamp_to(tiles[j].1, work))), j));
            (indices, members) = build_group(i, tiles, &snap_cands, work, tol);
            if !validate_group(&members, work, work_area, tol) {
                continue;
            }
        }
        for idx in indices {
            assigned[idx] = true;
        }
        members.sort_by_key(|&(_, r)| (r[0], r[1]));
        groups.push(members);
    }
    groups
}

/// Maps a member's snapped `pane` within `work` proportionally into the miniature `canvas` rect,
/// applying a `gap` inset on internal edges (edges that do not sit on the outer `work` border).
pub(crate) fn project_pane(canvas: [i32; 4], work: [i32; 4], pane: [i32; 4], gap: i32) -> Option<[i32; 4]> {
    let cw = width(canvas);
    let ch = height(canvas);
    let ww = width(work);
    let wh = height(work);
    if cw <= 0 || ch <= 0 || ww <= 0 || wh <= 0 {
        return None;
    }
    let p = clamp_to(pane, work);
    if width(p) <= 0 || height(p) <= 0 {
        return None;
    }
    let map_x = |x: i32| i64::from(canvas[0]) + (i64::from(x) - i64::from(work[0])) * cw / ww;
    let map_y = |y: i32| i64::from(canvas[1]) + (i64::from(y) - i64::from(work[1])) * ch / wh;
    let g = i64::from(gap.max(0));
    let mut left = map_x(p[0]);
    let mut top = map_y(p[1]);
    let mut right = map_x(p[2]);
    let mut bottom = map_y(p[3]);
    // Inset only internal edges so outer borders align flush with the canvas.
    let edge_eps = (ww.max(wh) / 64).max(4);
    if i64::from(p[0]) - i64::from(work[0]) > edge_eps {
        left += g;
    }
    if i64::from(work[2]) - i64::from(p[2]) > edge_eps {
        right -= g;
    }
    if i64::from(p[1]) - i64::from(work[1]) > edge_eps {
        top += g;
    }
    if i64::from(work[3]) - i64::from(p[3]) > edge_eps {
        bottom -= g;
    }
    let left = left.clamp(i64::from(canvas[0]), i64::from(canvas[2]) - 1);
    let top = top.clamp(i64::from(canvas[1]), i64::from(canvas[3]) - 1);
    let right = right.clamp(left + 1, i64::from(canvas[2]));
    let bottom = bottom.clamp(top + 1, i64::from(canvas[3]));
    Some([left as i32, top as i32, right as i32, bottom as i32])
}

fn rects_close(a: [i32; 4], b: [i32; 4], tol: i32) -> bool {
    (0..4).all(|i| near(a[i], b[i], tol))
}

unsafe fn monitor_work_areas() -> HashMap<isize, RECT> {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HMONITOR};
    unsafe extern "system" fn each(mon: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> i32 {
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) != 0 {
            (*(lp as *mut HashMap<isize, RECT>)).insert(mon_id(mon), mi.rcWork);
        }
        1
    }
    let mut map: HashMap<isize, RECT> = HashMap::new();
    EnumDisplayMonitors(null_mut(), null(), Some(each), &mut map as *mut _ as LPARAM);
    map
}

/// Refreshes the cached snap groups across all monitors while preserving cached groups that are
/// partially or fully minimized (and whose non-minimized members have not moved out of their slots).
pub(crate) unsafe fn refresh() {
    let mut wins: Vec<HWND> = Vec::new();
    EnumWindows(Some(collect), &mut wins as *mut _ as LPARAM);

    let mon_works = monitor_work_areas();
    let mut by_mon: HashMap<isize, (RECT, Vec<(usize, [i32; 4])>)> = HashMap::new();
    for w in wins {
        if IsWindow(w) == 0 || IsWindowVisible(w) == 0 || IsZoomed(w) != 0 || IsIconic(w) != 0 {
            continue;
        }
        let mon = MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST);
        let id = mon_id(mon);
        let Some(&work) = mon_works.get(&id) else { continue };
        let r = rect_to_arr(frame(w));
        by_mon.entry(id).or_insert_with(|| (work, Vec::new())).1.push((w as usize, r));
    }

    let tol = sc(24);
    let mut fresh: Vec<SnapGroup> = Vec::new();
    for (monitor, (work, tiles)) in by_mon {
        for group in detect_groups(rect_to_arr(work), &tiles, tol) {
            let members = group
                .into_iter()
                .map(|(id, r)| SnapMember { hwnd: id as HWND, rect: arr_to_rect(r) })
                .collect();
            fresh.push(SnapGroup { monitor, work, members });
        }
    }

    // Take previous cache before calling Win32 so no RefCell borrow is held across API calls.
    let old = SNAP_GROUPS.take();
    for mut g in old {
        let Some(&work) = mon_works.get(&g.monitor) else { continue };
        if !rects_close(rect_to_arr(work), rect_to_arr(g.work), tol) {
            continue;
        }
        g.members.retain(|m| {
            let w = m.hwnd;
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(w, 14, &mut cloaked as *mut _ as *mut _, 4);
            IsWindow(w) != 0 && IsWindowVisible(w) != 0 && cloaked == 0 && IsZoomed(w) == 0
        });
        if g.members.len() < 2 {
            continue;
        }
        // Reject if any overlapping fresh group contains a member outside `g`.
        // Fresh groups that are strict subsets of `g` (e.g. 2 visible windows of a 3-pane group where the 3rd is minimized)
        // are replaced by the fuller cached group `g`.
        let conflicts = fresh.iter().any(|fg| {
            let shares = fg.members.iter().any(|fm| g.members.iter().any(|gm| gm.hwnd == fm.hwnd));
            let is_strict_subset = fg.members.len() < g.members.len()
                && fg.members.iter().all(|fm| g.members.iter().any(|gm| gm.hwnd == fm.hwnd));
            shares && !is_strict_subset
        });
        if conflicts {
            continue;
        }
        let mut any_minimized = false;
        let mut intact = true;
        for m in &g.members {
            if IsIconic(m.hwnd) != 0 {
                any_minimized = true;
            } else if !rects_close(rect_to_arr(frame(m.hwnd)), rect_to_arr(m.rect), tol) {
                intact = false;
                break;
            }
        }
        if intact && any_minimized {
            fresh.retain(|fg| {
                !(fg.members.len() < g.members.len()
                    && fg.members.iter().all(|fm| g.members.iter().any(|gm| gm.hwnd == fm.hwnd)))
            });
            fresh.push(g);
        }
    }
    SNAP_GROUPS.set(fresh);
}

/// Refreshes snap groups and returns every group that includes at least one window from `wins`, deduplicated.
pub(crate) unsafe fn groups_for_windows(wins: &[HWND]) -> Vec<SnapGroup> {
    refresh();
    SNAP_GROUPS.with_borrow(|all| {
        all.iter()
            .filter(|g| g.members.iter().any(|m| wins.contains(&m.hwnd)))
            .cloned()
            .collect()
    })
}

/// Removes a destroyed or hidden window from cached snap groups, dropping groups with fewer than 2 members.
pub(crate) fn remove_window(w: HWND) {
    SNAP_GROUPS.with_borrow_mut(|all| {
        for g in all.iter_mut() {
            g.members.retain(|m| m.hwnd != w);
        }
        all.retain(|g| g.members.len() >= 2);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: [i32; 4] = [0, 0, 1920, 1032];

    #[test]
    fn detects_two_up_split() {
        let tiles = [(1, [0, 0, 960, 1032]), (2, [960, 0, 1920, 1032])];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn detects_three_column_split_sorted_left_to_right() {
        let tiles = [(3, [1280, 0, 1920, 1032]), (1, [0, 0, 640, 1032]), (2, [640, 0, 1280, 1032])];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn detects_one_plus_two_split() {
        let tiles = [
            (1, [0, 0, 960, 1032]),
            (2, [960, 0, 1920, 516]),
            (3, [960, 516, 1920, 1032]),
        ];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn detects_two_by_two_grid() {
        let tiles = [
            (4, [960, 516, 1920, 1032]),
            (2, [960, 0, 1920, 516]),
            (3, [0, 516, 960, 1032]),
            (1, [0, 0, 960, 516]),
        ];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 3, 2, 4]);
    }

    #[test]
    fn rejects_lone_half_snapped_window() {
        let tiles = [(1, [0, 0, 960, 1032])];
        assert!(detect_groups(WORK, &tiles, 20).is_empty());
    }

    #[test]
    fn rejects_overlapping_floating_windows() {
        let tiles = [(1, [100, 100, 1100, 900]), (2, [400, 150, 1400, 950])];
        assert!(detect_groups(WORK, &tiles, 20).is_empty());
    }

    #[test]
    fn floating_dialog_on_top_does_not_block_underlying_group() {
        let tiles = [
            (99, [600, 200, 1320, 800]), // floating window spanning center (~21%)
            (1, [0, 0, 960, 1032]),
            (2, [960, 0, 1920, 1032]),
        ];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn detects_two_stacked_groups_on_same_monitor() {
        let tiles = [
            (1, [0, 0, 960, 1032]),
            (2, [960, 0, 1920, 1032]),
            (3, [0, 0, 960, 1032]),
            (4, [960, 0, 1920, 1032]),
        ];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(groups[1].iter().map(|t| t.0).collect::<Vec<_>>(), vec![3, 4]);
    }

    #[test]
    fn accepts_slight_dpi_gap_tolerance() {
        let tiles = [(1, [0, 0, 954, 1028]), (2, [966, 0, 1920, 1028])];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
    }

    #[test]
    fn detects_on_negative_secondary_monitor_coords() {
        let neg_work = [-1920, -200, 0, 880];
        let tiles = [(1, [-1920, -200, -960, 880]), (2, [-960, -200, 0, 880])];
        let groups = detect_groups(neg_work, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn background_floating_window_does_not_steal_snapped_partner() {
        // Left half, then a floating window on the right in Z-order, then the real right half underneath.
        let tiles = [
            (1, [0, 0, 960, 1032]),
            (50, [1050, 120, 1650, 620]),
            (2, [960, 0, 1920, 1032]),
        ];
        let groups = detect_groups(WORK, &tiles, 20);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn project_pane_scales_proportionally_and_handles_edge_cases() {
        let canvas = [10, 30, 210, 130]; // 200x100
        let left = project_pane(canvas, WORK, [0, 0, 960, 1032], 2).unwrap();
        let right = project_pane(canvas, WORK, [960, 0, 1920, 1032], 2).unwrap();
        assert_eq!(left, [10, 30, 108, 130]);
        assert_eq!(right, [112, 30, 210, 130]);
        assert!(project_pane([0, 0, 0, 100], WORK, [0, 0, 960, 1032], 1).is_none());
        assert!(project_pane(canvas, [0, 0, 0, 0], [0, 0, 960, 1032], 1).is_none());
        assert!(project_pane(canvas, WORK, [500, 500, 500, 600], 1).is_none());
    }

    #[test]
    fn detects_partial_two_of_three_columns() {
        let ultrawide_work = [60, 0, 2560, 1080];
        let tiles = [(1, [60, 0, 891, 1080]), (2, [891, 0, 1725, 1080])];
        let groups = detect_groups(ultrawide_work, &tiles, 24);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn detects_partial_two_of_three_columns_with_floating_window_in_third_column() {
        let ultrawide_work = [60, 0, 2560, 1080];
        let tiles = [
            (1, [60, 0, 891, 1080]),
            (99, [1800, 120, 2400, 720]), // floating window inside 3rd column (touches 0 work edges)
            (2, [891, 0, 1725, 1080]),
        ];
        let groups = detect_groups(ultrawide_work, &tiles, 24);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn detects_partial_two_of_four_quadrants() {
        let tiles = [(1, [0, 0, 960, 516]), (2, [0, 516, 960, 1032])];
        let groups = detect_groups(WORK, &tiles, 24);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn detects_partial_left_half_plus_top_right() {
        let tiles = [(1, [0, 0, 960, 1032]), (2, [960, 0, 1920, 516])];
        let groups = detect_groups(WORK, &tiles, 24);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].iter().map(|t| t.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn rejects_disconnected_opposite_quadrants() {
        let tiles = [(1, [0, 0, 960, 516]), (2, [960, 516, 1920, 1032])];
        assert!(detect_groups(WORK, &tiles, 24).is_empty());
    }

    #[test]
    fn rejects_floating_window_next_to_snapped_half() {
        let tiles = [(1, [0, 0, 960, 1032]), (2, [960, 100, 1560, 800])];
        assert!(detect_groups(WORK, &tiles, 24).is_empty());
    }

    #[test]
    fn remove_window_drops_groups_below_two_members() {
        let w1 = 0x101usize as HWND;
        let w2 = 0x102usize as HWND;
        let w3 = 0x103usize as HWND;
        let r = arr_to_rect([0, 0, 640, 1032]);
        let work = arr_to_rect(WORK);
        SNAP_GROUPS.set(vec![SnapGroup {
            monitor: 0,
            work,
            members: vec![SnapMember { hwnd: w1, rect: r }, SnapMember { hwnd: w2, rect: r }, SnapMember { hwnd: w3, rect: r }],
        }]);
        remove_window(w1);
        assert_eq!(SNAP_GROUPS.with_borrow(|g| g.len()), 1);
        assert_eq!(SNAP_GROUPS.with_borrow(|g| g[0].members.len()), 2);
        remove_window(w2);
        assert!(SNAP_GROUPS.with_borrow(|g| g.is_empty()));
    }
}
