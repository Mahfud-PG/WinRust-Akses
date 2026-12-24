// name: Clipboard history
// author: Resolutefemi
// description: Keeps recent clipboard items searchable from Alt+Space
// permissions: clipboard

on clipboard(text) {
    if text == "" { return }
    let items = load("history", []);
    items = items.filter(|x| x != text);
    items.insert(0, text);
    if items.len() > 25 { items.truncate(25) }
    save("history", items);
}

search q {
    let items = load("history", []);
    let ql = q.to_lower();
    let out = [];
    for item in items {
        if ql == "" || item.to_lower().contains(ql) {
            let preview = if item.len() > 60 { item.sub_string(0, 60) + "..." } else { item };
            out.push(#{ title: preview, subtitle: "Copy from clipboard history", copy: item });
        }
    }
    out
}
