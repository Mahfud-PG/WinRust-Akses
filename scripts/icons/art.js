// SVG icon art by theguy000 (github.com/theguy000/prototype), variants A/B/C/E. Used by ../make-icons.mjs.
  const APP_COLORS = {
    "app": "#0078D4", "explorer": "#E6A832", "settings": "#4E8BFF", "topbar": "#2BB3A8",
    "wiztree": "#22B8CF", "photoview": "#8B5CF6", "calc": "#3B82F6", "notepad": "#10B981",
    "regedit": "#0EA5E9", "events": "#F59E0B", "devices": "#6366F1", "disks": "#14B8A6",
    "player": "#EC4899", "notify": "#F97316", "reshell": "#3B82F6", "chrome-rs": "#EF4444",
    "debloat": "#22C55E", "oxid-settings": "#F97316", "purge": "#E11D48", "rs-du": "#06B6D4",
    "rs-shell": "#8B5CF6", "rtaskmgr": "#10B981", "rust-search": "#3B82F6"
  };
  function hexToRgb(h) {
    const n = parseInt(h.slice(1), 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  function rgbToHex(r, g, b) {
    const c = v => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, "0");
    return "#" + c(r) + c(g) + c(b);
  }
  function mix(a, b, w) {
    const [ar, ag, ab] = hexToRgb(a), [br, bg, bb] = hexToRgb(b);
    return rgbToHex(ar * (1 - w) + br * w, ag * (1 - w) + bg * w, ab * (1 - w) + bb * w);
  }
  function lum(h) {
    const [r, g, b] = hexToRgb(h).map(v => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }

  function palette(themeKey, iconId, mode) {
    const th = THEMES[themeKey];
    const t = th.t;
    const acc = mode === "app" ? (APP_COLORS[iconId] || t.accent) : t.accent;
    const light = th.light;
    const accHi = mix(acc, "#FFFFFF", light ? 0.22 : 0.30);
    return {
      bg:       t.bg,
      ink:      t.text,
      paper:    light ? "#FFFFFF" : mix(t.hover, "#FFFFFF", 0.08),
      paperLo:  light ? mix(t.hover, t.line, 0.45) : mix(t.bg, t.hover, 0.7),
      plateTop: light ? mix(t.hover, t.active, 0.55) : mix(t.active, "#FFFFFF", 0.06),
      plateBot: light ? mix(t.active, t.line, 0.35) : t.bg,
      well:     light ? mix(t.line, t.text, 0.24) : mix(t.bg, "#000000", 0.35),
      termBg:   light ? mix(t.text, t.bg, 0.14) : mix(t.bg, "#000000", 0.28),
      termInk:  light ? "#EEF3FA" : t.text,
      rim:      light ? mix(t.line, t.text, 0.28) : mix(t.line, "#FFFFFF", 0.14),
      sh:       light ? "#0F172A" : "#000000",
      acc:      acc,
      accHi:    accHi,
      accLo:    mix(acc, "#000000", light ? 0.22 : 0.28),
      accSoft:  mix(t.hover, acc, light ? 0.22 : 0.24),
      onAcc:    lum(acc) > 0.42 ? "#101622" : "#FFFFFF",
      glassTop: light ? mix("#FFFFFF", acc, 0.14) : mix(t.active, acc, 0.24),
      glassBot: light ? mix(t.active, acc, 0.12) : mix(t.bg, acc, 0.08),
      glassOp:  light ? "0.78" : "0.66",
      sheenHi:  light ? "0.62" : "0.22",
      sheenMid: light ? "0.16" : "0.05",
      rimHi:    light ? "#FFFFFF" : mix("#FFFFFF", accHi, 0.35),
      rimHiOp:  light ? "0.85" : "0.48",
      rimLo:    light ? mix(t.line, t.text, 0.30) : mix(t.line, acc, 0.30),
      rimLoOp:  light ? "0.82" : "0.34",
      glowTop:  light ? "0.26" : "0.38",
      glowBot:  light ? "0.14" : "0.22",
      specOp:   light ? "0.80" : "0.42"
    };
  }

  function gearPath(teeth, rOut, rIn, toothW) {
    const pts = [];
    for (let i = 0; i < teeth; i++) {
      const a = (i / teeth) * Math.PI * 2;
      const step = (Math.PI * 2) / teeth;
      const a0 = a - step * toothW * 0.5;
      const a1 = a - step * toothW * 0.32;
      const a2 = a + step * toothW * 0.32;
      const a3 = a + step * toothW * 0.5;
      pts.push([rIn, a0], [rOut, a1], [rOut, a2], [rIn, a3]);
    }
    return pts.map(([r, a], i) => `${i === 0 ? "M" : "L"}${(32 + Math.cos(a) * r).toFixed(2)} ${(32 + Math.sin(a) * r).toFixed(2)}`).join(" ") + " Z";
  }

  function halfGearPath(cx, cy, rOut, rIn, rHole) {
    const pts = [[rIn, -Math.PI / 2]];
    const angles = [-62, -21, 21, 62].map(d => (d * Math.PI) / 180);
    const halfBase = (12 * Math.PI) / 180;
    const halfTip = (7.5 * Math.PI) / 180;
    for (const a of angles) {
      pts.push([rIn, a - halfBase], [rOut, a - halfTip], [rOut, a + halfTip], [rIn, a + halfBase]);
    }
    pts.push([rIn, Math.PI / 2]);
    const outer = pts.map(([r, a], i) => `${i === 0 ? "M" : "L"}${(cx + Math.cos(a) * r).toFixed(2)} ${(cy + Math.sin(a) * r).toFixed(2)}`).join(" ");
    return `${outer} L${cx.toFixed(2)} ${(cy + rHole).toFixed(2)} A${rHole} ${rHole} 0 0 0 ${cx.toFixed(2)} ${(cy - rHole).toFixed(2)} Z`;
  }

  const G_A = gearPath(8, 25.5, 19.6, 0.56);
  const G_B = gearPath(8, 20.5, 15.8, 0.56);
  const G_C = gearPath(8, 25.5, 19.8, 0.52);
  const G_E = gearPath(8, 24.5, 18.8, 0.54);
  const HG_WINRUST = halfGearPath(33.5, 32, 23.5, 18.5, 9.5);

  function wrapA(u, inner) {
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
      <defs>
        <linearGradient id="a1_${u}" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{{paper}}"/><stop offset="100%" stop-color="{{paperLo}}"/></linearGradient>
        <linearGradient id="a2_${u}" x1="0.1" y1="0" x2="0.9" y2="1"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="55%" stop-color="{{acc}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <linearGradient id="a2u_${u}" gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="54" y2="54"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="55%" stop-color="{{acc}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <filter id="as_${u}" x="-15%" y="-15%" width="130%" height="140%"><feDropShadow dx="0" dy="2.4" stdDeviation="2.1" flood-color="{{sh}}" flood-opacity="0.28"/></filter>
      </defs>
      <g filter="url(#as_${u})">${inner}</g></svg>`;
  }

  function wrapB(u, inner) {
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
      <defs>
        <linearGradient id="bp_${u}" x1="0.15" y1="0" x2="0.85" y2="1"><stop offset="0%" stop-color="{{glassTop}}" stop-opacity="{{glassOp}}"/><stop offset="100%" stop-color="{{glassBot}}" stop-opacity="{{glassOp}}"/></linearGradient>
        <linearGradient id="bsh_${u}" x1="0" y1="0" x2="0.78" y2="1"><stop offset="0%" stop-color="#FFFFFF" stop-opacity="{{sheenHi}}"/><stop offset="38%" stop-color="#FFFFFF" stop-opacity="{{sheenMid}}"/><stop offset="72%" stop-color="#FFFFFF" stop-opacity="0"/><stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/></linearGradient>
        <linearGradient id="brim_${u}" x1="0.1" y1="0" x2="0.9" y2="1"><stop offset="0%" stop-color="{{rimHi}}" stop-opacity="{{rimHiOp}}"/><stop offset="52%" stop-color="{{rim}}" stop-opacity="0.42"/><stop offset="100%" stop-color="{{rimLo}}" stop-opacity="{{rimLoOp}}"/></linearGradient>
        <linearGradient id="bin_${u}" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#FFFFFF" stop-opacity="{{specOp}}"/><stop offset="46%" stop-color="#FFFFFF" stop-opacity="0"/><stop offset="100%" stop-color="{{accHi}}" stop-opacity="0.14"/></linearGradient>
        <linearGradient id="ba_${u}" x1="0.1" y1="0" x2="0.9" y2="1"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="55%" stop-color="{{acc}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <linearGradient id="bau_${u}" gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="54" y2="54"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="55%" stop-color="{{acc}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <radialGradient id="bg_${u}" cx="50%" cy="14%" r="76%"><stop offset="0%" stop-color="{{accHi}}" stop-opacity="{{glowTop}}"/><stop offset="58%" stop-color="{{acc}}" stop-opacity="0.09"/><stop offset="100%" stop-color="{{acc}}" stop-opacity="0"/></radialGradient>
        <radialGradient id="bgb_${u}" cx="50%" cy="94%" r="58%"><stop offset="0%" stop-color="{{acc}}" stop-opacity="{{glowBot}}"/><stop offset="100%" stop-color="{{acc}}" stop-opacity="0"/></radialGradient>
        <filter id="bs_${u}" x="-12%" y="-12%" width="124%" height="130%"><feDropShadow dx="0" dy="2" stdDeviation="1.8" flood-color="{{sh}}" flood-opacity="0.32"/></filter>
      </defs>
      <rect x="4" y="4" width="56" height="56" rx="15" fill="url(#bp_${u})"/>
      <rect x="4.5" y="4.5" width="55" height="55" rx="14.5" fill="url(#bg_${u})"/>
      <rect x="4.5" y="4.5" width="55" height="55" rx="14.5" fill="url(#bgb_${u})"/>
      <rect x="4.5" y="4.5" width="55" height="55" rx="14.5" fill="url(#bsh_${u})"/>
      <rect x="4" y="4" width="56" height="56" rx="15" fill="none" stroke="url(#brim_${u})" stroke-width="1.4"/>
      <rect x="5.3" y="5.3" width="53.4" height="53.4" rx="13.7" fill="none" stroke="url(#bin_${u})" stroke-width="0.9"/>
      <path d="M17 5.2h30" stroke="#FFFFFF" stroke-opacity="{{specOp}}" stroke-width="1.15" stroke-linecap="round"/>
      <g filter="url(#bs_${u})">${inner}</g></svg>`;
  }

  function wrapC(u, inner) {
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
      <defs>
        <linearGradient id="c1_${u}" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <linearGradient id="c1u_${u}" gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="54" y2="54"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <filter id="cs_${u}" x="-12%" y="-12%" width="124%" height="130%"><feDropShadow dx="0" dy="2.2" stdDeviation="1.8" flood-color="{{sh}}" flood-opacity="0.28"/></filter>
      </defs>
      <g filter="url(#cs_${u})">${inner}</g></svg>`;
  }

  function wrapE(u, inner) {
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
      <defs>
        <linearGradient id="e1_${u}" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
        <linearGradient id="e1u_${u}" gradientUnits="userSpaceOnUse" x1="10" y1="10" x2="54" y2="54"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
      </defs>
      ${inner}</svg>`;
  }

  function isoCube(x, y, z, sz, top, left, right, st, sw) {
    const ox = 28, oy = 39;
    const dx = sz * 0.88, dy = sz * 0.5;
    const cx = ox + (x - y) * dx;
    const cy = oy + (x + y) * dy - z * sz;
    const p = (ax, ay) => `${(cx + ax).toFixed(1)},${(cy + ay).toFixed(1)}`;
    return `<polygon points="${p(0,-sz)} ${p(dx,-dy)} ${p(0,0)} ${p(-dx,-dy)}" fill="${top}" stroke="${st}" stroke-width="${sw}" stroke-linejoin="round"/>`
      + `<polygon points="${p(-dx,-dy)} ${p(0,0)} ${p(0,sz)} ${p(-dx,dy)}" fill="${left}" stroke="${st}" stroke-width="${sw}" stroke-linejoin="round"/>`
      + `<polygon points="${p(dx,-dy)} ${p(0,0)} ${p(0,sz)} ${p(dx,dy)}" fill="${right}" stroke="${st}" stroke-width="${sw}" stroke-linejoin="round"/>`;
  }

  function regeditCubes(topA, leftA, rightA, topB, leftB, rightB, st, sw) {
    const s = 8.6;
    return [
      isoCube(0, 0, 0, s, topA, leftA, rightA, st, sw),
      isoCube(0, 1, 0, s, topA, leftA, rightA, st, sw),
      isoCube(1, 0, 0, s, topA, leftA, rightA, st, sw),
      isoCube(1, 1, 0, s, topA, leftA, rightA, st, sw),
      isoCube(0, 0, 1, s, topA, leftA, rightA, st, sw),
      isoCube(0, 1, 1, s, topA, leftA, rightA, st, sw),
      isoCube(1, 1, 1, s, topA, leftA, rightA, st, sw),
      isoCube(1.55, -0.35, 1.35, s, topB, leftB, rightB, st, sw)
    ].join("");
  }

  function extraAInner(id, u, sub) {
    switch (id) {
      case "app":
        if (sub === "split") {
          return `
            <rect x="8" y="10" width="21" height="20" rx="5" fill="url(#a2_${u})"/>
            <rect x="8" y="34" width="21" height="20" rx="5" fill="url(#a2_${u})" opacity="0.82"/>
            <path d="${HG_WINRUST}" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2" stroke-linejoin="round"/>`;
        }
        return `
          <rect x="8" y="8" width="22.5" height="22.5" rx="4" fill="url(#a2u_${u})"/>
          <rect x="33.5" y="8" width="22.5" height="22.5" rx="4" fill="url(#a2u_${u})"/>
          <rect x="8" y="33.5" width="22.5" height="22.5" rx="4" fill="url(#a2u_${u})"/>
          <rect x="33.5" y="33.5" width="22.5" height="22.5" rx="4" fill="url(#a2u_${u})"/>
          <path d="M12 10.2h14.5M37.5 10.2h14.5" stroke="{{onAcc}}" stroke-opacity="0.32" stroke-width="1.4" stroke-linecap="round"/>`;
      case "wiztree": return `
        <rect x="7" y="9" width="50" height="46" rx="8" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <rect x="12" y="14" width="22" height="36" rx="4" fill="url(#a2_${u})"/>
        <rect x="37" y="14" width="15" height="19" rx="4" fill="{{accSoft}}" stroke="{{acc}}" stroke-opacity="0.45" stroke-width="1"/>
        <rect x="37" y="36" width="15" height="14" rx="4" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>`;
      case "photoview": return `
        <rect x="7" y="10" width="50" height="44" rx="8" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <circle cx="44" cy="22" r="4.8" fill="url(#a2_${u})"/>
        <path d="M10 44L23 29L33 39L40 31.5L54 44V46A5 5 0 0 1 49 51H15A5 5 0 0 1 10 46Z" fill="url(#a2_${u})"/>`;
      case "regedit": return regeditCubes("{{paper}}", "{{paperLo}}", "{{accSoft}}", "{{accHi}}", "{{acc}}", "{{accLo}}", "{{rim}}", 1.0);
      case "events": return `
        <rect x="9" y="11" width="46" height="44" rx="8" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <path d="M9 19a8 8 0 0 1 8-8h30a8 8 0 0 1 8 8v5H9v-5Z" fill="url(#a2_${u})"/>
        <rect x="19" y="6" width="4" height="9" rx="2" fill="{{ink}}"/>
        <rect x="41" y="6" width="4" height="9" rx="2" fill="{{ink}}"/>
        <circle cx="20" cy="33" r="3" fill="{{acc}}"/>
        <rect x="27" y="31.5" width="20" height="3" rx="1.5" fill="{{ink}}" opacity="0.72"/>
        <circle cx="20" cy="43" r="3" fill="{{acc}}" opacity="0.55"/>
        <rect x="27" y="41.5" width="14" height="3" rx="1.5" fill="{{ink}}" opacity="0.45"/>`;
      case "devices": return `
        <rect x="7" y="10" width="41" height="29" rx="5.5" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <rect x="10.5" y="13.5" width="34" height="21" rx="3" fill="{{accSoft}}"/>
        <path d="M14 29l7-7 6 5 6-8 8 10v2.5a3 3 0 0 1-3 3H14V29Z" fill="url(#a2_${u})" opacity="0.45"/>
        <rect x="23.5" y="39" width="8" height="6" rx="1" fill="{{rim}}"/>
        <rect x="16.5" y="45" width="22" height="3.2" rx="1.6" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1"/>
        <rect x="38" y="23" width="19" height="31" rx="4.5" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="41" y="26.5" width="13" height="20.5" rx="2.2" fill="url(#a2_${u})"/>
        <rect x="45" y="49.5" width="5" height="1.8" rx="0.9" fill="{{ink}}" opacity="0.55"/>`;
      case "disks": return `
        <path d="M12.5 18.5A4.5 4.5 0 0 1 16.9 15h30.2a4.5 4.5 0 0 1 4.4 3.5L56 35.5H8l4.5-17Z" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1.2" stroke-linejoin="round"/>
        <polygon points="17.5,23 46.5,23 48.5,28 15.5,28" fill="{{accSoft}}"/>
        <polygon points="17.5,23 36.2,23 36.8,28 15.5,28" fill="url(#a2_${u})"/>
        <rect x="7" y="34.5" width="50" height="16.5" rx="5.5" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <rect x="13" y="41" width="20" height="3.6" rx="1.8" fill="{{ink}}" opacity="0.45"/>
        <circle cx="41" cy="42.8" r="2.1" fill="{{ink}}" opacity="0.35"/>
        <circle cx="48.5" cy="42.8" r="2.8" fill="url(#a2_${u})"/>`;
      case "player": return `
        <circle cx="32" cy="32" r="24" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.3"/>
        <circle cx="32" cy="32" r="19" fill="{{accSoft}}"/>
        <path d="M26 21.5l18 10.5-18 10.5v-21Z" fill="url(#a2_${u})"/>`;
      case "notify": return `
        <path d="M32 10a14 14 0 0 0-14 14v11l-4 6h36l-4-6V24a14 14 0 0 0-14-14Z" fill="url(#a2_${u})"/>
        <path d="M25.5 45a6.5 6.5 0 0 0 13 0" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <circle cx="46" cy="16" r="6.5" fill="{{paper}}" stroke="{{acc}}" stroke-width="2.2"/>`;
      case "reshell": return `
        <rect x="16" y="9" width="40" height="32" rx="7" fill="{{accSoft}}" stroke="{{rim}}" stroke-width="1.1"/>
        <rect x="8" y="21" width="42" height="34" rx="7" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <path d="M8 28a7 7 0 0 1 7-7h28a7 7 0 0 1 7 7v4H8v-4Z" fill="url(#a2_${u})"/>
        <circle cx="15" cy="26.5" r="1.8" fill="{{onAcc}}"/>
        <circle cx="21" cy="26.5" r="1.8" fill="{{onAcc}}" opacity="0.7"/>`;
      case "chrome-rs": return `
        <circle cx="32" cy="32" r="24" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.3"/>
        <circle cx="32" cy="32" r="18" fill="none" stroke="url(#a2_${u})" stroke-width="5.5"/>
        <path d="M32 14v36M14 32h36" stroke="{{acc}}" stroke-opacity="0.45" stroke-width="2"/>
        <circle cx="32" cy="32" r="8" fill="url(#a2_${u})"/>`;
      case "debloat": return `
        <path d="M32 7l21 8v15c0 13-9 22-21 27C20 52 11 43 11 30V15l21-8Z" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <path d="M32 13l15 5.8v11.2c0 9.4-6.3 16-15 19.8-8.7-3.8-15-10.4-15-19.8V18.8L32 13Z" fill="url(#a2_${u})"/>
        <path d="M24.5 32.5l5 5 10.5-11" fill="none" stroke="{{onAcc}}" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"/>`;
      case "oxid-settings": return `
        <rect x="8" y="10" width="48" height="44" rx="9" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <path d="M16 23h32M16 32h32M16 41h32" stroke="{{rim}}" stroke-width="3" stroke-linecap="round"/>
        <circle cx="25" cy="23" r="4.8" fill="url(#a2_${u})"/>
        <circle cx="40" cy="32" r="4.8" fill="url(#a2_${u})"/>
        <circle cx="28" cy="41" r="4.8" fill="url(#a2_${u})"/>`;
      case "purge": return `
        <rect x="15" y="17" width="34" height="39" rx="6.5" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <rect x="11" y="12" width="42" height="7" rx="3.5" fill="url(#a2_${u})"/>
        <rect x="25" y="7" width="14" height="5" rx="2.5" fill="{{accLo}}"/>
        <path d="M24 26v21M32 26v21M40 26v21" stroke="{{acc}}" stroke-width="3" stroke-linecap="round"/>`;
      case "rs-du": return `
        <circle cx="32" cy="32" r="23" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.3"/>
        <path d="M32 9a23 23 0 0 1 23 23H32V9Z" fill="url(#a2_${u})"/>
        <path d="M32 32h23a23 23 0 0 1-14 21.2L32 32Z" fill="{{accSoft}}"/>
        <circle cx="32" cy="32" r="8.5" fill="{{paper}}" stroke="{{rim}}" stroke-width="1"/>`;
      case "rs-shell": return `
        <rect x="7" y="10" width="50" height="44" rx="8.5" fill="{{termBg}}" stroke="{{rim}}" stroke-width="1.4"/>
        <path d="M17 24l9 8-9 8" fill="none" stroke="url(#a2_${u})" stroke-width="3.6" stroke-linecap="round" stroke-linejoin="round"/>
        <path d="M31 40h15" stroke="{{termInk}}" stroke-width="3.4" stroke-linecap="round"/>`;
      case "rtaskmgr": return `
        <rect x="7" y="10" width="50" height="44" rx="8" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <path d="M11 36h9l5-14 7 22 6-14 5 6h10" fill="none" stroke="url(#a2_${u})" stroke-width="3.4" stroke-linecap="round" stroke-linejoin="round"/>`;
      default: return `
        <path d="M36.5 36.5L53 53" stroke="url(#a2u_${u})" stroke-width="7.2" stroke-linecap="round"/>
        <circle cx="27" cy="27" r="16.5" fill="url(#a1_${u})" stroke="url(#a2u_${u})" stroke-width="5.2"/>
        <path d="M18.5 21.5a10 10 0 0 1 11-5" fill="none" stroke="{{ink}}" stroke-opacity="0.28" stroke-width="2.2" stroke-linecap="round"/>`;
    }
  }

  function extraA(id, u, sub) {
    return wrapA(u, extraAInner(id, u, sub));
  }

  function extraB(id, u, sub) {
    const inner = extraAInner(id, u, sub)
      .replace(/url\(#a1_[^)]+\)/g, "{{paper}}")
      .replace(/url\(#a2_/g, "url(#ba_")
      .replace(/url\(#a2u_/g, "url(#bau_");
    return wrapB(u, `<g transform="translate(8,8) scale(0.75)">${inner}</g>`);
  }

  function extraC(id, u, sub) {
    switch (id) {
      case "app":
        if (sub === "split") {
          return wrapC(u, `
            <polygon points="10,10 29,10 29,30 8,30 8,12" fill="url(#c1_${u})"/>
            <polygon points="8,34 29,34 29,54 10,54 8,52" fill="url(#c1_${u})" opacity="0.82"/>
            <path d="${HG_WINRUST}" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.2" stroke-linejoin="miter"/>`);
        }
        return wrapC(u, `
          <polygon points="11,8 30.5,8 30.5,30.5 8,30.5 8,11" fill="url(#c1u_${u})"/>
          <polygon points="33.5,8 53,8 56,11 56,30.5 33.5,30.5" fill="url(#c1u_${u})"/>
          <polygon points="8,33.5 30.5,33.5 30.5,56 11,56 8,53" fill="url(#c1u_${u})"/>
          <polygon points="33.5,33.5 56,33.5 56,53 53,56 33.5,56" fill="url(#c1u_${u})"/>`);
      case "wiztree": return wrapC(u, `
        <polygon points="11,9 53,9 57,13 57,51 53,55 11,55 7,51 7,13" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="12" y="14" width="22" height="36" fill="url(#c1_${u})"/>
        <rect x="37" y="14" width="15" height="19" fill="{{accSoft}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="37" y="36" width="15" height="14" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>`);
      case "photoview": return wrapC(u, `
        <polygon points="11,10 53,10 57,14 57,50 53,54 11,54 7,50 7,14" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="40" y="17" width="9" height="9" fill="url(#c1_${u})"/>
        <polygon points="11,50 24,31 34,42 42,33 53,50" fill="url(#c1_${u})"/>`);
      case "regedit": return wrapC(u, regeditCubes("{{paper}}", "{{plateTop}}", "{{accSoft}}", "{{accHi}}", "{{acc}}", "{{accLo}}", "{{rim}}", 1.1));
      case "events": return wrapC(u, `
        <polygon points="12,11 52,11 55,14 55,52 52,55 12,55 9,52 9,14" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="9" y="11" width="46" height="12" fill="url(#c1_${u})"/>
        <rect x="18" y="31" width="6" height="6" fill="{{acc}}"/>
        <rect x="28" y="32.5" width="19" height="3" fill="{{ink}}" opacity="0.75"/>
        <rect x="18" y="42" width="6" height="6" fill="{{acc}}" opacity="0.55"/>
        <rect x="28" y="43.5" width="13" height="3" fill="{{ink}}" opacity="0.45"/>`);
      case "devices": return wrapC(u, `
        <polygon points="10,10 45,10 48,13 48,36 45,39 10,39 7,36 7,13" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="11" y="14" width="33" height="20.5" fill="{{accSoft}}"/>
        <rect x="23.5" y="39" width="8" height="6" fill="{{rim}}"/>
        <polygon points="18,45 37,45 39,48 16,48" fill="{{paper}}" stroke="{{rim}}" stroke-width="1"/>
        <polygon points="41,23 54,23 57,26 57,51 54,54 41,54 38,51 38,26" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="41.5" y="27" width="12" height="20" fill="url(#c1_${u})"/>
        <rect x="45" y="49.5" width="5" height="2" fill="{{ink}}" opacity="0.55"/>`);
      case "disks": return wrapC(u, `
        <polygon points="16,15 48,15 51,18 57,35 7,35 13,18" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1.3" stroke-linejoin="miter"/>
        <polygon points="17.5,23 46.5,23 48.5,28 15.5,28" fill="{{accSoft}}"/>
        <polygon points="17.5,23 36.2,23 36.8,28 15.5,28" fill="url(#c1_${u})"/>
        <polygon points="7,35 57,35 57,48 54,51 10,51 7,48" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="13" y="41" width="20" height="3.6" fill="{{ink}}" opacity="0.45"/>
        <rect x="39" y="41" width="4" height="3.6" fill="{{ink}}" opacity="0.32"/>
        <rect x="46" y="40.5" width="5" height="4.6" fill="url(#c1_${u})"/>`);
      case "player": return wrapC(u, `
        <polygon points="32,7 54,19.5 54,44.5 32,57 10,44.5 10,19.5" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="25,20 46,32 25,44" fill="url(#c1_${u})"/>`);
      case "notify": return wrapC(u, `
        <polygon points="24,11 40,11 46,20 46,36 51,42 13,42 18,36 18,20" fill="url(#c1_${u})"/>
        <rect x="26" y="45" width="12" height="6" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.2"/>`);
      case "reshell": return wrapC(u, `
        <polygon points="18,9 54,9 57,12 57,41 15,41 15,12" fill="{{accSoft}}" stroke="{{rim}}" stroke-width="1.2"/>
        <polygon points="10,21 48,21 51,24 51,52 48,55 10,55 7,52 7,24" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <rect x="7" y="21" width="44" height="10" fill="url(#c1_${u})"/>`);
      case "chrome-rs": return wrapC(u, `
        <polygon points="32,7 54,19.5 54,44.5 32,57 10,44.5 10,19.5" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="32,14 48,23 48,41 32,50 16,41 16,23" fill="none" stroke="url(#c1_${u})" stroke-width="4.5"/>
        <polygon points="32,24 39,28 39,36 32,40 25,36 25,28" fill="url(#c1_${u})"/>`);
      case "debloat": return wrapC(u, `
        <polygon points="32,7 53,15 53,33 32,57 11,33 11,15" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="32,13 47,19 47,32 32,50 17,32 17,19" fill="url(#c1_${u})"/>
        <path d="M24 31l5 5 11-11" fill="none" stroke="{{onAcc}}" stroke-width="3.2" stroke-linecap="square"/>`);
      case "oxid-settings": return wrapC(u, `
        <polygon points="12,10 52,10 56,14 56,50 52,54 12,54 8,50 8,14" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <path d="M16 23h32M16 32h32M16 41h32" stroke="{{rim}}" stroke-width="3"/>
        <rect x="21" y="18.5" width="9" height="9" fill="url(#c1_${u})"/>
        <rect x="36" y="27.5" width="9" height="9" fill="url(#c1_${u})"/>
        <rect x="24" y="36.5" width="9" height="9" fill="url(#c1_${u})"/>`);
      case "purge": return wrapC(u, `
        <polygon points="15,18 49,18 47,55 17,55" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="11,12 53,12 55,15 55,19 9,19 9,15" fill="url(#c1_${u})"/>
        <rect x="25" y="7" width="14" height="5" fill="{{accLo}}"/>
        <path d="M24 26v21M32 26v21M40 26v21" stroke="{{acc}}" stroke-width="3" stroke-linecap="square"/>`);
      case "rs-du": return wrapC(u, `
        <polygon points="32,7 54,19.5 54,44.5 32,57 10,44.5 10,19.5" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="32,7 54,19.5 54,32 32,32" fill="url(#c1_${u})"/>
        <polygon points="32,32 54,32 54,44.5 32,57" fill="{{accSoft}}"/>
        <rect x="26" y="26" width="12" height="12" fill="{{paper}}" stroke="{{rim}}" stroke-width="1"/>`);
      case "rs-shell": return wrapC(u, `
        <polygon points="11,10 53,10 57,14 57,50 53,54 11,54 7,50 7,14" fill="{{termBg}}" stroke="{{rim}}" stroke-width="1.4"/>
        <path d="M17 24l9 8-9 8" fill="none" stroke="url(#c1_${u})" stroke-width="3.6" stroke-linecap="square"/>
        <path d="M31 40h15" stroke="{{termInk}}" stroke-width="3.4" stroke-linecap="square"/>`);
      case "rtaskmgr": return wrapC(u, `
        <polygon points="11,10 53,10 57,14 57,50 53,54 11,54 7,50 7,14" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <path d="M11 36h9l5-14 7 22 6-14 5 6h10" fill="none" stroke="url(#c1_${u})" stroke-width="3.4" stroke-linecap="square"/>`);
      default: return wrapC(u, `
        <path d="M36 36l17 17" stroke="url(#c1u_${u})" stroke-width="7" stroke-linecap="square"/>
        <polygon points="27,10 42,18.5 42,35.5 27,44 12,35.5 12,18.5" fill="{{paper}}" stroke="url(#c1u_${u})" stroke-width="5"/>`);
    }
  }

  function extraE(id, u, sub) {
    switch (id) {
      case "app":
        if (sub === "split") {
          return wrapE(u, `
            <rect x="8" y="10" width="20" height="19.5" rx="4.5" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2.2"/>
            <rect x="8" y="34.5" width="20" height="19.5" rx="4.5" fill="url(#e1_${u})" fill-opacity="0.72" stroke="{{ink}}" stroke-width="2.2"/>
            <path d="${HG_WINRUST}" fill="{{paper}}" fill-opacity="0.55" stroke="{{ink}}" stroke-width="2.3" stroke-linejoin="round"/>`);
        }
        return wrapE(u, `
          <rect x="8.5" y="8.5" width="21" height="21" rx="3.5" fill="url(#e1u_${u})" stroke="{{ink}}" stroke-width="2.2"/>
          <rect x="34.5" y="8.5" width="21" height="21" rx="3.5" fill="url(#e1u_${u})" stroke="{{ink}}" stroke-width="2.2"/>
          <rect x="8.5" y="34.5" width="21" height="21" rx="3.5" fill="url(#e1u_${u})" stroke="{{ink}}" stroke-width="2.2"/>
          <rect x="34.5" y="34.5" width="21" height="21" rx="3.5" fill="url(#e1u_${u})" stroke="{{ink}}" stroke-width="2.2"/>`);
      case "wiztree": return wrapE(u, `
        <rect x="8" y="10" width="48" height="44" rx="7" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <rect x="13" y="15" width="20" height="34" rx="3" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="1.8"/>
        <rect x="37" y="15" width="14" height="16" rx="3" fill="none" stroke="{{ink}}" stroke-width="2"/>
        <rect x="37" y="35" width="14" height="14" rx="3" fill="none" stroke="{{ink}}" stroke-width="2"/>`);
      case "photoview": return wrapE(u, `
        <rect x="8" y="11" width="48" height="42" rx="7" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <circle cx="43" cy="22" r="4.5" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="1.8"/>
        <path d="M11 48l12-15 9 10 7-8 14 13" fill="none" stroke="{{ink}}" stroke-width="2.4" stroke-linejoin="round" stroke-linecap="round"/>`);
      case "regedit": return wrapE(u, regeditCubes("{{paper}}", "{{paperLo}}", "{{accSoft}}", "{{accHi}}", "{{acc}}", "{{accLo}}", "{{ink}}", 1.8));
      case "events": return wrapE(u, `
        <rect x="9" y="12" width="46" height="43" rx="7" fill="{{paper}}" fill-opacity="0.6"/>
        <path d="M9 19a7 7 0 0 1 7-7h32a7 7 0 0 1 7 7v5H9v-5Z" fill="url(#e1_${u})"/>
        <rect x="9" y="12" width="46" height="43" rx="7" fill="none" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M9 24h46M21 8v7M43 8v7M19 34h26M19 43h17" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="round"/>`);
      case "devices": return wrapE(u, `
        <rect x="8" y="10" width="39" height="28" rx="5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.3"/>
        <path d="M27.5 38v7M19 45h17" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="round"/>
        <rect x="38" y="23" width="18" height="30" rx="4" fill="{{bg}}" stroke="{{ink}}" stroke-width="2.3"/>
        <rect x="41.5" y="27" width="11" height="19" rx="1.8" fill="url(#e1_${u})"/>
        <path d="M45 49.5h4" stroke="{{ink}}" stroke-width="2" stroke-linecap="round"/>`);
      case "disks": return wrapE(u, `
        <path d="M13 18.5A4 4 0 0 1 16.9 15.5h30.2a4 4 0 0 1 3.9 3L55.5 35H8.5L13 18.5Z" fill="{{plateTop}}" fill-opacity="0.55" stroke="{{ink}}" stroke-width="2.3" stroke-linejoin="round"/>
        <polygon points="17.5,23 36.2,23 36.8,27.5 15.5,27.5" fill="url(#e1_${u})"/>
        <rect x="8" y="34.5" width="48" height="16" rx="5" fill="{{paper}}" fill-opacity="0.7" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M15 42.5h17" stroke="{{ink}}" stroke-width="2.4" stroke-linecap="round"/>
        <circle cx="47.5" cy="42.5" r="2.6" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="1.5"/>`);
      case "player": return wrapE(u, `
        <circle cx="32" cy="32" r="23" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M26 21l18 11-18 11V21Z" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2.1" stroke-linejoin="round"/>`);
      case "notify": return wrapE(u, `
        <path d="M32 10a13.5 13.5 0 0 0-13.5 13.5V35l-4.5 6h36l-4.5-6V23.5A13.5 13.5 0 0 0 32 10Z" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2.4" stroke-linejoin="round"/>
        <path d="M26 45a6 6 0 0 0 12 0" fill="none" stroke="{{ink}}" stroke-width="2.4" stroke-linecap="round"/>`);
      case "reshell": return wrapE(u, `
        <rect x="17" y="10" width="38" height="30" rx="6" fill="{{plateTop}}" fill-opacity="0.55" stroke="{{ink}}" stroke-width="2.2"/>
        <rect x="9" y="21" width="40" height="33" rx="6" fill="{{paper}}" fill-opacity="0.75"/>
        <path d="M9 27a6 6 0 0 1 6-6h28a6 6 0 0 1 6 6v5H9v-5Z" fill="url(#e1_${u})"/>
        <rect x="9" y="21" width="40" height="33" rx="6" fill="none" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M9 32h40" stroke="{{ink}}" stroke-width="2.1"/>`);
      case "chrome-rs": return wrapE(u, `
        <circle cx="32" cy="32" r="23" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M32 9v46M9 32h46" stroke="{{ink}}" stroke-opacity="0.45" stroke-width="2"/>
        <circle cx="32" cy="32" r="10" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2.2"/>`);
      case "debloat": return wrapE(u, `
        <path d="M32 8l20 7.5V30c0 12.5-8.5 21-20 26-11.5-5-20-13.5-20-26V15.5L32 8Z" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4" stroke-linejoin="round"/>
        <path d="M32 14l14 5.2V30c0 8.8-5.8 14.8-14 18.4-8.2-3.6-14-9.6-14-18.4V19.2L32 14Z" fill="url(#e1_${u})"/>
        <path d="M25 32l4.8 4.8 9.8-10.2" fill="none" stroke="{{onAcc}}" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"/>`);
      case "oxid-settings": return wrapE(u, `
        <rect x="8" y="10" width="48" height="44" rx="7.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M16 23h32M16 32h32M16 41h32" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="round"/>
        <circle cx="25" cy="23" r="4.5" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2"/>
        <circle cx="40" cy="32" r="4.5" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2"/>
        <circle cx="28" cy="41" r="4.5" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2"/>`);
      case "purge": return wrapE(u, `
        <rect x="16" y="18" width="32" height="37" rx="5.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <rect x="11" y="12" width="42" height="6.5" rx="3" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2.2"/>
        <path d="M25 12V9a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v3M25 27v19M32 27v19M39 27v19" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="round"/>`);
      case "rs-du": return wrapE(u, `
        <circle cx="32" cy="32" r="23" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M32 9a23 23 0 0 1 23 23H32V9Z" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="2.2" stroke-linejoin="round"/>
        <circle cx="32" cy="32" r="7.5" fill="{{bg}}" stroke="{{ink}}" stroke-width="2.2"/>`);
      case "rs-shell": return wrapE(u, `
        <rect x="8" y="11" width="48" height="42" rx="7.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M18 24l9 8-9 8" fill="none" stroke="url(#e1_${u})" stroke-width="3.4" stroke-linecap="round" stroke-linejoin="round"/>
        <path d="M32 40h14" stroke="{{ink}}" stroke-width="2.8" stroke-linecap="round"/>`);
      case "rtaskmgr": return wrapE(u, `
        <rect x="8" y="11" width="48" height="42" rx="7.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
        <path d="M12 36h9l5-14 7 22 6-14 5 6h8" fill="none" stroke="url(#e1_${u})" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"/>`);
      default: return wrapE(u, `
        <path d="M37.5 37.5L53 53" stroke="{{ink}}" stroke-width="5.2" stroke-linecap="round"/>
        <circle cx="27" cy="27" r="15.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.6"/>
        <circle cx="27" cy="27" r="9" fill="url(#e1u_${u})"/>`);
    }
  }

  function svgTemplate(v, id, u, sub) {
    if (v === "A") {
      if (id === "explorer") return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
        <defs>
          <linearGradient id="a1_${u}" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{{acc}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
          <linearGradient id="a2_${u}" x1="0" y1="0" x2="0.2" y2="1"><stop offset="0%" stop-color="{{accHi}}"/><stop offset="55%" stop-color="{{acc}}"/><stop offset="100%" stop-color="{{accLo}}"/></linearGradient>
          <linearGradient id="a3_${u}" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="{{paper}}"/><stop offset="100%" stop-color="{{paperLo}}"/></linearGradient>
          <filter id="as_${u}" x="-15%" y="-15%" width="130%" height="140%"><feDropShadow dx="0" dy="2.5" stdDeviation="2.2" flood-color="{{sh}}" flood-opacity="0.3"/></filter>
        </defs>
        <g filter="url(#as_${u})">
          <path d="M7 17.5A5.5 5.5 0 0 1 12.5 12h12.2a5 5 0 0 1 3.7 1.6l3.1 3.4H51.5A5.5 5.5 0 0 1 57 22.5v25A6.5 6.5 0 0 1 50.5 54h-37A6.5 6.5 0 0 1 7 47.5v-30Z" fill="url(#a1_${u})"/>
          <rect x="13" y="19.5" width="38" height="16" rx="3.5" fill="url(#a3_${u})" stroke="{{rim}}" stroke-width="0.9"/>
          <path d="M7 27.5A4.5 4.5 0 0 1 11.5 23h14.8a4 4 0 0 1 2.8 1.2l2.1 2.1a4 4 0 0 0 2.8 1.2h18.5A4.5 4.5 0 0 1 57 32v15.5A6.5 6.5 0 0 1 50.5 54h-37A6.5 6.5 0 0 1 7 47.5v-20Z" fill="url(#a2_${u})"/>
          <path d="M11.5 23.6h14.6a3.5 3.5 0 0 1 2.5 1l2.2 2.2a4.5 4.5 0 0 0 3.2 1.3h18.2" fill="none" stroke="{{onAcc}}" stroke-opacity="0.45" stroke-width="1.2" stroke-linecap="round"/>
          <rect x="14" y="45.5" width="16" height="2.6" rx="1.3" fill="{{onAcc}}" opacity="0.42"/>
        </g></svg>`;
      if (id === "settings") return wrapA(u, `
        <path d="${G_A}" fill="url(#a2_${u})" stroke="{{accLo}}" stroke-width="0.9" stroke-linejoin="round"/>
        <circle cx="32" cy="32" r="12.5" fill="url(#a1_${u})" stroke="{{accLo}}" stroke-opacity="0.45" stroke-width="1.1"/>
        <circle cx="32" cy="32" r="6.2" fill="url(#a2_${u})" stroke="{{accLo}}" stroke-width="0.8"/>`);
      if (id === "topbar") return wrapA(u, `
        <rect x="6" y="19" width="52" height="26" rx="9" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <rect x="11" y="25" width="12" height="14" rx="4" fill="url(#a2_${u})"/>
        <rect x="26.5" y="26.5" width="11" height="11" rx="3.2" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="29.5" y="40" width="5" height="2" rx="1" fill="{{acc}}"/>
        <rect x="40.5" y="26.5" width="11" height="11" rx="3.2" fill="{{accSoft}}" stroke="{{rim}}" stroke-width="0.9"/>`);
      if (id === "notepad") return wrapA(u, `
        <rect x="14" y="12" width="39" height="45" rx="6.5" fill="{{accSoft}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="10" y="9" width="39" height="45" rx="6.5" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.1"/>
        <path d="M10 15.5A6.5 6.5 0 0 1 16.5 9h26A6.5 6.5 0 0 1 49 15.5V20H10v-4.5Z" fill="url(#a2_${u})"/>
        <rect x="17" y="6" width="3.6" height="7" rx="1.8" fill="{{ink}}"/>
        <rect x="27.7" y="6" width="3.6" height="7" rx="1.8" fill="{{ink}}"/>
        <rect x="38.4" y="6" width="3.6" height="7" rx="1.8" fill="{{ink}}"/>
        <rect x="16.5" y="26.5" width="26" height="2.8" rx="1.4" fill="{{ink}}" opacity="0.72"/>
        <rect x="16.5" y="33.5" width="26" height="2.8" rx="1.4" fill="{{ink}}" opacity="0.48"/>
        <rect x="16.5" y="40.5" width="17" height="2.8" rx="1.4" fill="{{acc}}"/>`);
      if (id === "calc") return wrapA(u, `
        <rect x="10" y="6" width="44" height="52" rx="9" fill="url(#a1_${u})" stroke="{{rim}}" stroke-width="1.2"/>
        <rect x="15" y="11" width="34" height="11" rx="3.5" fill="{{well}}" stroke="{{rim}}" stroke-width="1.1"/>
        <rect x="15" y="25.5" width="15.5" height="13.5" rx="3.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="33.5" y="25.5" width="15.5" height="13.5" rx="3.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="15" y="41.5" width="15.5" height="13.5" rx="3.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="33.5" y="41.5" width="15.5" height="13.5" rx="3.5" fill="url(#a2_${u})"/>
        <path d="M18.75 32.25h8M22.75 28.25v8M37.25 32.25h8M19.75 45.25l6 6M25.75 45.25l-6 6" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="round"/>
        <path d="M37.25 46.25h8M37.25 50.25h8" stroke="{{onAcc}}" stroke-width="2.4" stroke-linecap="round"/>`);
      return extraA(id, u, sub);
    }

    if (v === "B") {
      if (id === "explorer") return wrapB(u, `<path d="M14 21a3.5 3.5 0 0 1 3.5-3.5h9.2l3.3 3.5h16.5A3.5 3.5 0 0 1 50 24.5v18.5a4.5 4.5 0 0 1-4.5 4.5h-27A4.5 4.5 0 0 1 14 43V21Z" fill="{{accLo}}"/>
        <rect x="18" y="23" width="28" height="9" rx="2.5" fill="{{paper}}"/>
        <path d="M14 28a3.5 3.5 0 0 1 3.5-3.5h11l3 3h15A3.5 3.5 0 0 1 50 31v12a4.5 4.5 0 0 1-4.5 4.5h-27A4.5 4.5 0 0 1 14 43V28Z" fill="url(#ba_${u})"/>
        <rect x="19" y="41" width="12" height="2.4" rx="1.2" fill="{{onAcc}}" opacity="0.5"/>`);
      if (id === "settings") return wrapB(u, `<path d="${G_B}" fill="url(#ba_${u})" stroke="{{accLo}}" stroke-width="0.8"/>
        <circle cx="32" cy="32" r="10.8" fill="{{paper}}" stroke="{{rim}}" stroke-width="0.9"/>
        <circle cx="32" cy="32" r="5.6" fill="url(#ba_${u})"/>
        <circle cx="32" cy="32" r="2.7" fill="{{plateBot}}"/>`);
      if (id === "topbar") return wrapB(u, `<rect x="10" y="22" width="44" height="20" rx="7" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.1"/>
        <rect x="14" y="26.5" width="10" height="11" rx="3" fill="url(#ba_${u})"/>
        <rect x="27" y="27.5" width="9" height="9" rx="2.6" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="0.9"/>
        <rect x="29.5" y="38.5" width="4" height="1.8" rx="0.9" fill="{{acc}}"/>
        <rect x="39" y="27.5" width="9" height="9" rx="2.6" fill="{{accSoft}}"/>`);
      if (id === "notepad") return wrapB(u, `<rect x="17" y="14" width="30" height="36" rx="5" fill="{{paper}}" stroke="{{rim}}" stroke-width="1"/>
        <path d="M17 19a5 5 0 0 1 5-5h20a5 5 0 0 1 5 5v4H17v-4Z" fill="url(#ba_${u})"/>
        <rect x="22" y="27.5" width="20" height="2.6" rx="1.3" fill="{{ink}}" opacity="0.72"/>
        <rect x="22" y="33.5" width="20" height="2.6" rx="1.3" fill="{{ink}}" opacity="0.48"/>
        <rect x="22" y="39.5" width="13" height="2.6" rx="1.3" fill="{{acc}}"/>`);
      if (id === "calc") return wrapB(u, `<rect x="15" y="12" width="34" height="40" rx="6.5" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.1"/>
        <rect x="19" y="16" width="26" height="8.5" rx="2.5" fill="{{well}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="19" y="27" width="12" height="10.5" rx="2.6" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="0.9"/>
        <rect x="33" y="27" width="12" height="10.5" rx="2.6" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="0.9"/>
        <rect x="19" y="39.5" width="12" height="10.5" rx="2.6" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="0.9"/>
        <rect x="33" y="39.5" width="12" height="10.5" rx="2.6" fill="url(#ba_${u})"/>
        <path d="M22.2 32.25h5.6M25 29.45v5.6M36.2 32.25h5.6M22.8 42.55l4.4 4.4M27.2 42.55l-4.4 4.4" stroke="{{ink}}" stroke-width="1.9" stroke-linecap="round"/>
        <path d="M36.2 43.35h5.6M36.2 46.15h5.6" stroke="{{onAcc}}" stroke-width="2" stroke-linecap="round"/>`);
      return extraB(id, u, sub);
    }

    if (v === "C") {
      if (id === "explorer") return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
        <defs>
          <linearGradient id="ce1_${u}" x1="32" y1="8" x2="32" y2="27.5" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#E2930E"/><stop offset="100%" stop-color="#C67206"/></linearGradient>
          <linearGradient id="ce2_${u}" x1="15" y1="14.5" x2="49" y2="56" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#FFE15C"/><stop offset="55%" stop-color="#FFC62A"/><stop offset="100%" stop-color="#F5A80A"/></linearGradient>
          <linearGradient id="ce3_${u}" x1="32" y1="14.5" x2="32" y2="20.5" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#FFF4B0" stop-opacity="0.7"/><stop offset="100%" stop-color="#FFE15C" stop-opacity="0"/></linearGradient>
          <linearGradient id="ce4_${u}" x1="32" y1="38.5" x2="32" y2="56" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#DC5E22"/><stop offset="100%" stop-color="#B64210"/></linearGradient>
          <clipPath id="cec_${u}"><path d="M4 22.5Q4 19 7.5 19H19Q22 19 24.32 17.1L25.18 16.4Q27.5 14.5 30.5 14.5H56.5Q60 14.5 60 18V52Q60 56 56 56H8Q4 56 4 52Z"/></clipPath>
        </defs>
        <path d="M4 12Q4 8 8 8H20.5Q23.5 8 25.62 10.12L26.38 10.88Q28.5 13 31.5 13H56Q60 13 60 17V52Q60 56 56 56H8Q4 56 4 52Z" fill="url(#ce1_${u})"/>
        <path d="M4 22.5Q4 19 7.5 19H19Q22 19 24.32 17.1L25.18 16.4Q27.5 14.5 30.5 14.5H56.5Q60 14.5 60 18V52Q60 56 56 56H8Q4 56 4 52Z" fill="url(#ce2_${u})"/>
        <path d="M4 22.5Q4 19 7.5 19H19Q22 19 24.32 17.1L25.18 16.4Q27.5 14.5 30.5 14.5H56.5Q60 14.5 60 18V52Q60 56 56 56H8Q4 56 4 52Z" fill="none" stroke="url(#ce3_${u})" stroke-width="0.5" clip-path="url(#cec_${u})"/>
        <path d="M16.12 56Q15.25 56 15.19 55.13L15.12 53.98Q15.04 52.86 16.15 52.7L18.8 52.31Q19.84 52.16 20.25 51.2L20.34 50.98Q20.74 50.02 20.14 49.15L18.59 46.91Q17.96 45.98 18.75 45.19L21.19 42.75Q21.98 41.96 22.91 42.59L25.11 44.12Q26.02 44.74 27.03 44.32L27.25 44.23Q28.27 43.81 28.47 42.73L28.95 40.09Q29.15 38.99 30.28 38.99H33.72Q34.85 38.99 35.05 40.09L35.53 42.73Q35.73 43.81 36.74 44.23L36.97 44.32Q37.98 44.74 38.89 44.12L41.09 42.59Q42.02 41.96 42.81 42.75L45.25 45.19Q46.04 45.98 45.41 46.91L43.85 49.15Q43.26 50.02 43.66 50.98L43.76 51.2Q44.16 52.16 45.2 52.31L47.85 52.7Q48.96 52.86 48.88 53.98L48.81 55.13Q48.75 56 47.88 56Z" fill="url(#ce4_${u})"/>
        <rect x="24.5" y="50" width="15" height="2.125" rx="1.06" fill="#7A2907"/></svg>`;
      if (id === "settings") return wrapC(u, `<path d="${G_C}" fill="url(#c1_${u})" stroke="{{accLo}}" stroke-width="1"/>
        <polygon points="32,16 45.8,24 45.8,40 32,48 18.2,40 18.2,24" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.1"/>
        <polygon points="32,22 40.7,27 40.7,37 32,42 23.3,37 23.3,27" fill="url(#c1_${u})"/>
        <polygon points="32,26.8 36.5,29.4 36.5,34.6 32,37.2 27.5,34.6 27.5,29.4" fill="{{bg}}"/>`);
      if (id === "topbar") return wrapC(u, `<polygon points="11,20 53,20 58,25 58,39 53,44 11,44 6,39 6,25" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="12,26 22,26 24,28 24,38 12,38" fill="url(#c1_${u})"/>
        <rect x="27.5" y="26.5" width="10.5" height="10.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="0.9"/>
        <rect x="30" y="39.5" width="5.5" height="2" fill="{{acc}}"/>
        <rect x="41.5" y="26.5" width="10.5" height="10.5" fill="{{accSoft}}" stroke="{{rim}}" stroke-width="0.9"/>`);
      if (id === "notepad") return wrapC(u, `<polygon points="11,8 42,8 53,19 53,52 49,56 15,56 11,52" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="42,8 53,19 42,19" fill="url(#c1_${u})"/>
        <rect x="11" y="8" width="6.5" height="48" fill="url(#c1_${u})"/>
        <rect x="23" y="25" width="22" height="3" fill="{{ink}}" opacity="0.78"/>
        <rect x="23" y="33" width="22" height="3" fill="{{ink}}" opacity="0.5"/>
        <rect x="23" y="41" width="14" height="3" fill="{{acc}}"/>`);
      if (id === "calc") return wrapC(u, `<polygon points="15,6 49,6 54,11 54,53 49,58 15,58 10,53 10,11" fill="{{paper}}" stroke="{{rim}}" stroke-width="1.3"/>
        <polygon points="15,11 49,11 49,22 15,22" fill="{{well}}" stroke="{{rim}}" stroke-width="1.1"/>
        <rect x="15" y="25.5" width="15.5" height="13.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="33.5" y="25.5" width="15.5" height="13.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <rect x="15" y="41.5" width="15.5" height="13.5" fill="{{plateTop}}" stroke="{{rim}}" stroke-width="1"/>
        <polygon points="33.5,41.5 49,41.5 49,51.5 45.5,55 33.5,55" fill="url(#c1_${u})"/>
        <path d="M18.75 32.25h8M22.75 28.25v8M37.25 32.25h8M19.75 45.25l6 6M25.75 45.25l-6 6" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="square"/>
        <path d="M37.25 46.25h8M37.25 50.25h8" stroke="{{onAcc}}" stroke-width="2.4" stroke-linecap="square"/>`);
      return extraC(id, u, sub);
    }

    if (id === "explorer") return wrapE(u, `<path d="M8 19a5 5 0 0 1 5-5h12l4.5 5H51a5 5 0 0 1 5 5v24a5.5 5.5 0 0 1-5.5 5.5h-37A5.5 5.5 0 0 1 8 48V19Z" fill="{{paper}}" fill-opacity="0.6"/>
      <path d="M8 19a5 5 0 0 1 5-5h12l4.5 5H51a5 5 0 0 1 5 5v4.5H8V19Z" fill="url(#e1_${u})" opacity="0.92"/>
      <path d="M8 19a5 5 0 0 1 5-5h12l4.5 5H51a5 5 0 0 1 5 5v24a5.5 5.5 0 0 1-5.5 5.5h-37A5.5 5.5 0 0 1 8 48V19Z" fill="none" stroke="{{ink}}" stroke-width="2.4" stroke-linejoin="round"/>
      <path d="M8 28.5h48" stroke="{{ink}}" stroke-width="2.2"/>`);
    if (id === "settings") return wrapE(u, `<path d="${G_E}" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4" stroke-linejoin="round"/>
      <circle cx="32" cy="32" r="10.5" fill="url(#e1_${u})"/>
      <circle cx="32" cy="32" r="4.5" fill="{{bg}}" stroke="{{ink}}" stroke-width="2"/>`);
    if (id === "topbar") return wrapE(u, `<rect x="5" y="20" width="54" height="24" rx="7.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
      <rect x="11.5" y="26.5" width="11" height="11" rx="2.8" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="1.9"/>
      <rect x="26.5" y="26.5" width="11" height="11" rx="2.8" fill="none" stroke="{{ink}}" stroke-width="2.1"/>
      <rect x="41.5" y="26.5" width="11" height="11" rx="2.8" fill="none" stroke="{{ink}}" stroke-opacity="0.38" stroke-width="2"/>`);
    if (id === "notepad") return wrapE(u, `<rect x="13" y="9" width="38" height="46" rx="6" fill="{{paper}}" fill-opacity="0.6"/>
      <path d="M13 15a6 6 0 0 1 6-6h26a6 6 0 0 1 6 6v6H13v-6Z" fill="url(#e1_${u})"/>
      <rect x="13" y="9" width="38" height="46" rx="6" fill="none" stroke="{{ink}}" stroke-width="2.4"/>
      <path d="M13 21h38M21 30h22M21 38h22M21 46h13" stroke="{{ink}}" stroke-width="2.3" stroke-linecap="round"/>`);
    if (id === "calc") return wrapE(u, `<rect x="11" y="7" width="42" height="50" rx="7.5" fill="{{paper}}" fill-opacity="0.6" stroke="{{ink}}" stroke-width="2.4"/>
      <rect x="16.5" y="12.5" width="31" height="9.5" rx="2.5" fill="{{well}}" fill-opacity="0.45" stroke="{{ink}}" stroke-width="2.1"/>
      <rect x="33.5" y="40.5" width="14.5" height="12" rx="3.2" fill="url(#e1_${u})" stroke="{{ink}}" stroke-width="1.8"/>
      <path d="M19.2 32h7.6M23 28.2v7.6M37 32h7.6M20.2 43.7l5.6 5.6M25.8 43.7l-5.6 5.6" stroke="{{ink}}" stroke-width="2.4" stroke-linecap="round"/>
      <path d="M37.2 44.7h7.1M37.2 48.3h7.1" stroke="{{onAcc}}" stroke-width="2.3" stroke-linecap="round"/>`);
    return extraE(id, u, sub);
  }
module.exports = { APP_COLORS, palette, svgTemplate };
