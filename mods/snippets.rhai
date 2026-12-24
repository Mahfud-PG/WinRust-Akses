// name: Text snippets
// author: Resolutefemi
// description: Expands ;date, ;time, and ;sig into formatted text anywhere you type
// permissions: keyboard

let sig = setting("signature", "Best regards");

expand ";date" { today() }
expand ";time" { time() }
expand ";sig" { sig }
