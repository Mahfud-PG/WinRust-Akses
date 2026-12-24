#[path = "../src/start_pins.rs"]
mod start_pins;

use start_pins::{DropAction, PinLayout, StartItem, classify_drop, reorder_index};

#[test]
fn pinned_page_is_enabled_by_default() {
    assert!(start_pins::pins_page_on(0));
}

#[test]
fn disabled_setting_hides_all_pins() {
    assert_eq!(start_pins::visible_pin_count(1, true, 3), 0);
}

#[test]
fn search_hides_pins_even_when_the_pinned_page_is_enabled() {
    assert_eq!(start_pins::visible_pin_count(0, false, 3), 0);
    assert_eq!(start_pins::visible_pin_count(0, true, 3), 3);
}

#[test]
fn enabled_pinned_page_with_no_pins_has_no_visible_pins() {
    assert_eq!(start_pins::visible_pin_count(0, true, 0), 0);
}

#[test]
fn round_trip_parse_and_serialize_preserves_order_and_groups() {
    let raw = "\
C:\\Apps\\Firefox.lnk
[Work]
  C:\\Apps\\Code.lnk
  C:\\Apps\\Terminal.lnk
C:\\Apps\\Spotify.lnk
[Tools]
  C:\\Apps\\Calc.lnk
  C:\\Apps\\Notepad.lnk
  C:\\Apps\\Paint.lnk";

    let layout = PinLayout::parse(raw);
    assert_eq!(layout.items.len(), 4);
    assert_eq!(layout.items[0], StartItem::App(r"C:\Apps\Firefox.lnk".into()));
    assert_eq!(
        layout.items[1],
        StartItem::Group {
            name: "Work".into(),
            apps: vec![r"C:\Apps\Code.lnk".into(), r"C:\Apps\Terminal.lnk".into()],
        }
    );
    assert_eq!(layout.items[2], StartItem::App(r"C:\Apps\Spotify.lnk".into()));
    assert_eq!(
        layout.items[3],
        StartItem::Group {
            name: "Tools".into(),
            apps: vec![r"C:\Apps\Calc.lnk".into(), r"C:\Apps\Notepad.lnk".into(), r"C:\Apps\Paint.lnk".into()],
        }
    );
    assert_eq!(layout.serialize(), raw);
    assert_eq!(PinLayout::parse(&layout.serialize()), layout);
}

#[test]
fn backward_compatible_flat_list_and_crlf_bom() {
    let raw = "\u{feff}C:\\One.lnk\r\n\r\nC:\\Two.lnk\r\nC:\\Three.lnk\r\n";
    let layout = PinLayout::parse(raw);
    assert_eq!(
        layout.items,
        vec![
            StartItem::App(r"C:\One.lnk".into()),
            StartItem::App(r"C:\Two.lnk".into()),
            StartItem::App(r"C:\Three.lnk".into()),
        ]
    );
    assert_eq!(layout.all_paths(), vec![r"C:\One.lnk", r"C:\Two.lnk", r"C:\Three.lnk"]);
}

#[test]
fn parse_enforces_case_insensitive_uniqueness_and_normalizes_malformed_groups() {
    let raw = "\
C:\\Apps\\Alpha.lnk
[Empty]
[Single]
  C:\\Apps\\Beta.lnk
[DupCollapse]
  c:\\apps\\alpha.lnk
  C:\\Apps\\Gamma.lnk
[  [Bad]  ]
  C:\\Apps\\Delta.lnk
  C:\\Apps\\Epsilon.lnk
[   ]
  C:\\Apps\\Zeta.lnk
  C:\\Apps\\Eta.lnk";

    let layout = PinLayout::parse(raw);
    assert_eq!(
        layout.items,
        vec![
            StartItem::App(r"C:\Apps\Alpha.lnk".into()),
            StartItem::App(r"C:\Apps\Beta.lnk".into()),
            StartItem::App(r"C:\Apps\Gamma.lnk".into()),
            StartItem::Group {
                name: "Bad".into(),
                apps: vec![r"C:\Apps\Delta.lnk".into(), r"C:\Apps\Epsilon.lnk".into()],
            },
            StartItem::Group {
                name: "New group".into(),
                apps: vec![r"C:\Apps\Zeta.lnk".into(), r"C:\Apps\Eta.lnk".into()],
            },
        ]
    );
}

#[test]
fn orphan_indented_line_becomes_top_level_app() {
    let layout = PinLayout::parse("  C:\\Apps\\Orphan.lnk\n");
    assert_eq!(layout.items, vec![StartItem::App(r"C:\Apps\Orphan.lnk".into())]);
}

#[test]
fn pin_unpin_toggle_and_contains_are_case_insensitive() {
    let mut layout = PinLayout::default();
    assert!(layout.is_empty());
    assert!(!layout.contains(""));
    assert!(!layout.pin("   "));
    assert!(!layout.pin("C:\\Bad\nPath.lnk"));

    assert!(layout.pin(r"C:\Apps\Code.lnk"));
    assert!(!layout.is_empty());
    assert!(layout.contains(r"c:\apps\code.lnk"));
    assert!(!layout.pin(r"C:\APPS\CODE.LNK"));

    assert!(!layout.toggle(r"c:\apps\code.lnk"));
    assert!(layout.is_empty());
    assert!(layout.toggle(r"C:\Apps\Code.lnk"));
    assert!(layout.contains(r"C:\Apps\Code.lnk"));
}

#[test]
fn unpin_inside_group_dissolves_at_one_and_preserves_slot() {
    let mut layout = PinLayout::parse("C:\\A.lnk\n[Work]\n  C:\\B.lnk\n  C:\\C.lnk\nC:\\D.lnk");
    assert!(layout.contains(r"c:\b.lnk"));
    assert!(layout.unpin(r"c:\b.lnk"));
    assert_eq!(
        layout.items,
        vec![
            StartItem::App(r"C:\A.lnk".into()),
            StartItem::App(r"C:\C.lnk".into()),
            StartItem::App(r"C:\D.lnk".into()),
        ]
    );
    assert!(!layout.unpin(r"C:\Missing.lnk"));
}

#[test]
fn reorder_top_moves_items_in_both_directions() {
    let mut layout = PinLayout::parse("C:\\A.lnk\nC:\\B.lnk\nC:\\C.lnk");
    assert!(layout.reorder_top(0, 2));
    assert_eq!(layout.all_paths(), vec![r"C:\B.lnk", r"C:\C.lnk", r"C:\A.lnk"]);

    assert!(layout.reorder_top(2, 0));
    assert_eq!(layout.all_paths(), vec![r"C:\A.lnk", r"C:\B.lnk", r"C:\C.lnk"]);

    assert!(!layout.reorder_top(1, 1));
    assert!(!layout.reorder_top(0, 5));
    assert!(!layout.reorder_top(5, 0));
}

#[test]
fn drop_on_top_creates_group_adds_to_group_and_rejects_nested_groups() {
    let mut layout = PinLayout::parse("C:\\A.lnk\nC:\\B.lnk\nC:\\C.lnk");

    // Drag App 0 onto App 2 -> target adjusts to index 1, target app stays first in group.
    assert_eq!(layout.drop_on_top(0, 2, "New group"), Some(1));
    assert_eq!(
        layout.items,
        vec![
            StartItem::App(r"C:\B.lnk".into()),
            StartItem::Group {
                name: "New group".into(),
                apps: vec![r"C:\C.lnk".into(), r"C:\A.lnk".into()],
            },
        ]
    );

    // Drag App 0 onto existing Group 1 -> appends to group, group shifts to index 0.
    assert_eq!(layout.drop_on_top(0, 1, "Ignored"), Some(0));
    assert_eq!(
        layout.items,
        vec![StartItem::Group {
            name: "New group".into(),
            apps: vec![r"C:\C.lnk".into(), r"C:\A.lnk".into(), r"C:\B.lnk".into()],
        }]
    );

    // Group-on-item drop is rejected so caller falls back to reorder_top.
    layout.pin(r"C:\D.lnk");
    assert_eq!(layout.drop_on_top(0, 1, "Nope"), None);
    assert_eq!(layout.drop_on_top(1, 1, "Nope"), None);
    assert_eq!(layout.drop_on_top(0, 9, "Nope"), None);
}

#[test]
fn drop_on_top_from_after_target_keeps_target_index() {
    let mut layout = PinLayout::parse("C:\\A.lnk\nC:\\B.lnk\nC:\\C.lnk");
    assert_eq!(layout.drop_on_top(2, 0, "  [Work]\n"), Some(0));
    assert_eq!(
        layout.items,
        vec![
            StartItem::Group {
                name: "Work".into(),
                apps: vec![r"C:\A.lnk".into(), r"C:\C.lnk".into()],
            },
            StartItem::App(r"C:\B.lnk".into()),
        ]
    );
}

#[test]
fn rename_group_sanitizes_and_rejects_empty_or_non_group() {
    let mut layout = PinLayout::parse("C:\\A.lnk\n[Old]\n  C:\\B.lnk\n  C:\\C.lnk");
    assert!(!layout.rename_group(0, "NotAGroup"));
    assert!(!layout.rename_group(1, "   \r\n[]  "));
    assert!(!layout.rename_group(5, "OutOfBounds"));

    assert!(layout.rename_group(1, "  [Dev\r\n Tools]  "));
    assert_eq!(
        layout.items[1],
        StartItem::Group {
            name: "Dev Tools".into(),
            apps: vec![r"C:\B.lnk".into(), r"C:\C.lnk".into()],
        }
    );
}

#[test]
fn reorder_in_group_reorders_members_only() {
    let mut layout = PinLayout::parse("[Work]\n  C:\\A.lnk\n  C:\\B.lnk\n  C:\\C.lnk");
    assert!(layout.reorder_in_group(0, 0, 2));
    assert_eq!(layout.all_paths(), vec![r"C:\B.lnk", r"C:\C.lnk", r"C:\A.lnk"]);
    assert!(!layout.reorder_in_group(0, 1, 1));
    assert!(!layout.reorder_in_group(0, 0, 3));
    assert!(!layout.reorder_in_group(1, 0, 1));
}

#[test]
fn ungroup_item_dissolves_two_item_group_and_respects_insert_at() {
    let mut layout = PinLayout::parse("C:\\A.lnk\n[Work]\n  C:\\B.lnk\n  C:\\C.lnk\nC:\\D.lnk");
    assert!(layout.ungroup_item(1, 0, None));
    assert_eq!(
        layout.items,
        vec![
            StartItem::App(r"C:\A.lnk".into()),
            StartItem::App(r"C:\C.lnk".into()),
            StartItem::App(r"C:\B.lnk".into()),
            StartItem::App(r"C:\D.lnk".into()),
        ]
    );

    let mut layout2 = PinLayout::parse("C:\\A.lnk\n[Work]\n  C:\\B.lnk\n  C:\\C.lnk\n  C:\\D.lnk");
    assert!(layout2.ungroup_item(1, 1, Some(0)));
    assert_eq!(
        layout2.items,
        vec![
            StartItem::App(r"C:\C.lnk".into()),
            StartItem::App(r"C:\A.lnk".into()),
            StartItem::Group {
                name: "Work".into(),
                apps: vec![r"C:\B.lnk".into(), r"C:\D.lnk".into()],
            },
        ]
    );
    assert!(!layout2.ungroup_item(0, 0, None));
    assert!(!layout2.ungroup_item(2, 9, None));
}

#[test]
fn classify_drop_splits_outer_reorder_and_inner_stack_zones() {
    // cell_w = 100 -> center 44% is 28..=72
    // from < target: left edge inserts before target (target - 1), right edge inserts after target (target)
    assert_eq!(classify_drop(false, 0, 2, 0, 100), DropAction::Reorder(1));
    assert_eq!(classify_drop(false, 0, 2, 27, 100), DropAction::Reorder(1));
    assert_eq!(classify_drop(false, 0, 2, 28, 100), DropAction::StackOn(2));
    assert_eq!(classify_drop(false, 0, 2, 50, 100), DropAction::StackOn(2));
    assert_eq!(classify_drop(false, 0, 2, 72, 100), DropAction::StackOn(2));
    assert_eq!(classify_drop(false, 0, 2, 73, 100), DropAction::Reorder(2));
    assert_eq!(classify_drop(false, 0, 2, 100, 100), DropAction::Reorder(2));

    // from > target: left edge inserts before target (target), right edge inserts after target (target + 1)
    assert_eq!(classify_drop(false, 2, 0, 27, 100), DropAction::Reorder(0));
    assert_eq!(classify_drop(false, 2, 0, 50, 100), DropAction::StackOn(0));
    assert_eq!(classify_drop(false, 2, 0, 73, 100), DropAction::Reorder(1));

    // Dragging a group or dropping on self always reorders using hovered edge.
    assert_eq!(classify_drop(true, 0, 2, 49, 100), DropAction::Reorder(1));
    assert_eq!(classify_drop(true, 0, 2, 50, 100), DropAction::Reorder(2));
    assert_eq!(classify_drop(true, 2, 0, 49, 100), DropAction::Reorder(0));
    assert_eq!(classify_drop(true, 2, 0, 50, 100), DropAction::Reorder(1));
    assert_eq!(classify_drop(false, 2, 2, 50, 100), DropAction::Reorder(2));
    assert_eq!(classify_drop(false, 0, 2, 0, 0), DropAction::Reorder(2));
}

#[test]
fn reorder_index_handles_left_and_right_edges_for_members_and_top() {
    let mut layout = PinLayout::parse("[Work]\n  C:\\A.lnk\n  C:\\B.lnk\n  C:\\C.lnk");
    // Move 0 to left edge of 1 -> 0 (no-op)
    assert_eq!(reorder_index(0, 1, 10, 100), 0);
    assert!(!layout.reorder_in_group(0, 0, 0));
    // Move 0 to right edge of 1 -> 1 (after B)
    let to = reorder_index(0, 1, 60, 100);
    assert_eq!(to, 1);
    assert!(layout.reorder_in_group(0, 0, to));
    assert_eq!(layout.all_paths(), vec![r"C:\B.lnk", r"C:\A.lnk", r"C:\C.lnk"]);
    // Move 2 to left edge of 0 -> 0 (before B)
    let to = reorder_index(2, 0, 10, 100);
    assert_eq!(to, 0);
    assert!(layout.reorder_in_group(0, 2, to));
    assert_eq!(layout.all_paths(), vec![r"C:\C.lnk", r"C:\B.lnk", r"C:\A.lnk"]);
}

#[test]
fn parse_with_default_uses_custom_fallback_group_name() {
    let layout = PinLayout::parse_with_default("[  ]\n  C:\\A.lnk\n  C:\\B.lnk", "Neue Gruppe");
    assert_eq!(
        layout.items,
        vec![StartItem::Group {
            name: "Neue Gruppe".into(),
            apps: vec![r"C:\A.lnk".into(), r"C:\B.lnk".into()],
        }]
    );
}
