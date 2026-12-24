from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
STRING = r'"(?:[^"\\]|\\.)*"'
CALL = re.compile(r'\btf?!\s*\(\s*(' + STRING + r')\s*,\s*(' + STRING +
                  r')((?:\s*,\s*\w+\s*:\s*' + STRING + r')*)')
ARM = re.compile(r'(\w+)\s*:\s*(' + STRING + r')')


def placeholders(value):
    # A Rust escape such as \u{2026} is punctuation, not a format argument.
    return sorted(re.findall(r'(?<!\\u){[^{}]*}', value))


def check():
    tables = (ROOT / 'common/src/tables.rs').read_text(encoding='utf-8')
    section = tables.split('Lang::ZhTw => match en {')[1].split('_ => return None')[0]
    keys = set(re.findall(r'^\s*(' + STRING + r') => "[^"]+', section, re.M))
    bar_hint = next(line for line in section.splitlines() if 'Desktop hotkeys' in line).split('=>')[1]
    if 'Win+Ctrl+1/2/3' not in bar_hint:
        yield 'The virtual desktop shortcut does not match the default Win+Ctrl+number.'
    menus = (ROOT / 'plugins/topbar/src/fly/menus.rs').read_text(encoding='utf-8')
    if not any(m[2] == '"Remove Windows junk (irreversible)"' and
               all(term in dict(ARM.findall(m[3])).get('tw', '') for term in ('應用程式', '無法復原'))
               for m in CALL.finditer(menus)):
        yield 'The purge command must warn about irreversible app removal.'
    for key in ('Text file', 'Media file'):
        if f'"{key}"' not in keys:
            yield f'Missing file association label: {key}'
    data = (ROOT / 'plugins/rtaskmgr-win32/src/data.rs').read_text(encoding='utf-8')
    disk = next(m for m in CALL.finditer(data) if 'The disk responds slowly' in m[2])
    if '{:.0} ms' not in dict(ARM.findall(disk[3])).get('tw', '').split('%')[0]:
        yield 'Disk response time must precede the busy percentage.'
    actions = (ROOT / 'common/src/shortcuts.rs').read_text(encoding='utf-8').split('actions! {', 1)[1].split('\n}', 1)[0]
    for row in actions.splitlines():
        fields = re.findall(STRING, row)
        if fields and (len(fields) < 7 or fields[6] == '""'):
            yield f'Missing inline shortcut translation for {fields[0]}'
    # (start marker, end marker, index of English string per row)
    groups = {
        'plugins/topbar/src/emoji.rs': ('const CATS:', '\n];', 1),
        'src/main.rs': ('const PLUGINS:', '\n];', 1),
        'common/src/style.rs': ('pub const START_LINKS:', '\n];', 2),
        'plugins/rust-search/src/run.rs': ('pub const KNOWN:', '\n];', 2),
        'plugins/oxid-settings/src/main.rs': ('const ACCENTS:', '\n];', 1),
        'plugins/wintools/src/gui.rs': ('const TOOLS:', '\n];', 2),
        'src/install/wintools_links.rs': ('pub(crate) const WT_LINKS:', '\n];', 1),
    }
    for name, (start, end, index) in groups.items():
        source = (ROOT / name).read_text(encoding='utf-8')
        rows = source.split(start, 1)[1].split(end, 1)[0].splitlines()
        for row in rows:
            fields = re.findall(STRING, row)
            if len(fields) > index and fields[index] not in keys and fields[index] not in ('"Microsoft Store"', '"Windows PowerShell"'):
                yield f'{name}: missing table entry for {fields[index]}'

    bar = ROOT / 'plugins/topbar/src'
    menu = (bar / 'main.rs').read_text(encoding='utf-8')
    for block in ('WINX_TOOLS', 'WINX_POWER'):
        for row in menu.split('const ' + block + ':')[1].split('\n];')[0].splitlines():
            fields = re.findall(STRING, row)
            if len(fields) > 1 and fields[1] not in keys:
                yield f'{block}: missing {fields[1]}'
    for file, labels in {
        'topbar/src/emoji.rs': ['Search emoji', 'No results', 'Search symbols'],
        'topbar/src/popups.rs': ['Hidden icons', 'Volume', 'Start', 'Battery {p}%{}'],
        'topbar/src/pins.rs': ['Added to Start: {}', 'Already in Start'],
    }.items():
        source = (ROOT / 'plugins' / file).read_text(encoding='utf-8')
        translated = {m[2] for m in CALL.finditer(source) if 'tw' in dict(ARM.findall(m[3]))}
        for label in labels:
            if f'"{label}"' not in translated:
                yield f'{file}: missing translation for {label}'

    for folder in ('src', 'common/src', 'plugins', 'ReShell'):
        for path in (ROOT / folder).rglob('*.rs'):
            if 'target' in path.relative_to(ROOT).parts:
                continue
            name = path.relative_to(ROOT).as_posix()
            source = path.read_text(encoding='utf-8')
            if name == 'common/src/lib.rs':
                source = source.split('#[cfg(test)]\nmod tests')[0]
            for match in CALL.finditer(source):
                if source[source.rfind('\n', 0, match.start()) + 1:match.start()].lstrip().startswith('//'):
                    continue
                en = match[2]
                tw = dict(ARM.findall(match[3])).get('tw')
                line = source.count('\n', 0, match.start()) + 1
                if not tw or tw == '""':
                    yield f'{name}:{line} missing tw: {en}'
                elif placeholders(en) != placeholders(tw):
                    yield f'{name}:{line} format mismatch: {en} / {tw}'
                elif en.split(r'\t')[1:] != tw.split(r'\t')[1:]:
                    yield f'{name}:{line} shortcut mismatch: {en} / {tw}'


if __name__ == '__main__':
    errors = list(check())
    for error in errors:
        print(error)
    print(f'{len(errors)} translation errors')
    sys.exit(bool(errors))
