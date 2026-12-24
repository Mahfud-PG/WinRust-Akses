use super::*;

unsafe fn label(dc:HDC,mut r:RECT,font:HFONT,value:&str,color:u32,align:u32) {
    let old=SelectObject(dc,font);
    SetTextColor(dc,color);
    SetBkMode(dc,TRANSPARENT as i32);
    let mut b=w(value);
    DrawTextW(dc,b.as_mut_ptr(),-1,&mut r,align|DT_SINGLELINE|DT_VCENTER|DT_END_ELLIPSIS|DT_NOPREFIX);
    SelectObject(dc,old);
}

pub(super) unsafe fn draw(v:&View,item:&DRAWITEMSTRUCT) {
    let (dc,mut r,id)=(item.hDC,item.rcItem,item.CtlID as i32);
    let selected=item.itemState & ODS_SELECTED!=0;
    let p=pal();
    let bg=if id==IDOK { p.accent } else if selected { p.active } else if id==LIST { p.bg } else { p.hover };
    let old=SetDCBrushColor(dc,bg);
    FillRect(dc,&r,GetStockObject(DC_BRUSH) as _);
    SetDCBrushColor(dc,old);
    if item.itemState & ODS_FOCUS!=0 { DrawFocusRect(dc,&r); }
    if id==LIST {
        let Some(&i)=v.visible.borrow().get(item.itemID as usize) else { return };
        let rows=v.rows.borrow();
        let row=&rows[i];
        r.left+=v.px(9);
        label(dc,r,v.glyphs,if row.dir {"\u{e8b7}"} else {"\u{e8a5}"},if row.dir {p.accent}else{p.dim},DT_LEFT);
        r.left+=v.px(28);
        r.right-=v.px(10);
        if !row.dir {
            let size=if row.size>=1048576 {format!("{:.1} MiB",row.size as f64/1048576.0)}
                else if row.size>=1024 {format!("{} KiB",row.size.div_ceil(1024))}else{format!("{} B",row.size)};
            label(dc,r,v.font,&size,p.dim,DT_RIGHT);
            r.right-=v.px(115);
        }
        label(dc,r,v.font,&row.name,p.text,DT_LEFT);
    } else {
        let mut align=DT_CENTER;
        if (PLACE..PLACE+5).contains(&id) {
            r.left+=v.px(10);
            let icon=["\u{e80f}","\u{e7f4}","\u{e896}","\u{e8a5}","\u{eb9f}"][(id-PLACE) as usize];
            label(dc,r,v.glyphs,icon,p.accent,DT_LEFT);
            r.left+=v.px(27);
            align=DT_LEFT;
        }
        let color=if item.itemState & ODS_DISABLED!=0 { p.dim } else if id==IDOK { 0xffffff } else { p.text };
        label(dc,r,v.font,&text(item.hwndItem),color,align);
    }
}
