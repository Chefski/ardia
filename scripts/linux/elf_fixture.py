import struct

SHT_STRTAB = 3
SHT_GNU_VERNEED = 0x6ffffffe


def _section(kind, offset, size, link=0, info=0, align=1):
    return struct.pack('<IIQQQQIIQQ', 0, kind, 0, 0, offset, size, link, info, align, 0)


def elf_needing(*versions, library='libc.so.6', verneed_size=None, strings_size=None, link=1, first_aux=16, last_aux_next=0, verneed_next=0, need_count=1):
    strings = b'\x00' + library.encode() + b'\x00'
    names = []
    for version in versions:
        names.append(len(strings))
        strings += version.encode() + b'\x00'
    verneed = struct.pack('<HHIII', 1, len(versions), 1, first_aux, verneed_next)
    for index, name in enumerate(names):
        following = last_aux_next if index == len(names) - 1 else 16
        verneed += struct.pack('<IHHII', 0, 0, index + 2, name, following)
    strings_at = 64
    verneed_at = strings_at + len(strings)
    verneed_at += -verneed_at % 4
    sections_at = verneed_at + len(verneed)
    sections_at += -sections_at % 8
    header = (b'\x7fELF' + bytes([2, 1, 1]) + bytes(9)
              + struct.pack('<HHIQQQIHHHHHH', 3, 62, 1, 0, 0, sections_at, 0, 64, 0, 0, 64, 3, 0))
    body = bytearray(header)
    body += strings
    body += bytes(verneed_at - len(body))
    body += verneed
    body += bytes(sections_at - len(body))
    body += bytes(64)
    body += _section(SHT_STRTAB, strings_at, len(strings) if strings_size is None else strings_size)
    body += _section(SHT_GNU_VERNEED, verneed_at, len(verneed) if verneed_size is None else verneed_size, link=link, info=need_count, align=4)
    return bytes(body)


SHT_DYNAMIC = 6
SHT_DYNSYM = 11
DT_NEEDED = 1
DT_SONAME = 14
DT_RPATH = 15
DT_RUNPATH = 29
STB_GLOBAL = 1
STB_WEAK = 2
STT_FUNC = 2
STV_HIDDEN = 2


def _aligned(body, alignment):
    body += bytes(-len(body) % alignment)
    return len(body)


def elf_linking(needed=(), soname=None, runpath=None, rpath=None, exports=(), hidden=(), imports=(), weak=(), glibc=('GLIBC_2.2.5',)):
    strings = bytearray(b'\x00')

    def name(text):
        at = len(strings)
        strings.extend(text.encode() + b'\x00')
        return at

    dynamic = [(DT_NEEDED, name(library)) for library in needed]
    if soname is not None:
        dynamic.append((DT_SONAME, name(soname)))
    if runpath is not None:
        dynamic.append((DT_RUNPATH, name(runpath)))
    if rpath is not None:
        dynamic.append((DT_RPATH, name(rpath)))
    dynamic.append((0, 0))
    symbols = [bytes(24)]
    for symbol, binding, visibility, section in ([(item, STB_GLOBAL, 0, 1) for item in exports] + [(item, STB_GLOBAL, STV_HIDDEN, 1) for item in hidden]
                                                 + [(item, STB_GLOBAL, 0, 0) for item in imports] + [(item, STB_WEAK, 0, 1) for item in weak]):
        symbols.append(struct.pack('<IBBHQQ', name(symbol), binding << 4 | STT_FUNC, visibility, section, 0x1000, 8))
    verneed = b''
    if glibc:
        library = name('libc.so.6')
        version_names = [name(version) for version in glibc]
        verneed = struct.pack('<HHIII', 1, len(glibc), library, 16, 0)
        for index, version_name in enumerate(version_names):
            verneed += struct.pack('<IHHII', 0, 0, index + 2, version_name, 0 if index == len(version_names) - 1 else 16)
    body = bytearray(64)
    strings_at = len(body)
    body += strings
    verneed_at = _aligned(body, 8)
    body += verneed
    dynamic_at = _aligned(body, 8)
    body += b''.join(struct.pack('<qQ', tag, value) for tag, value in dynamic)
    symbols_at = _aligned(body, 8)
    body += b''.join(symbols)
    sections_at = _aligned(body, 8)
    sections = [bytes(64), _section(SHT_STRTAB, strings_at, len(strings)),
                _section(SHT_DYNAMIC, dynamic_at, 16 * len(dynamic), link=1, align=8),
                _section(SHT_DYNSYM, symbols_at, 24 * len(symbols), link=1, info=1, align=8)]
    if verneed:
        sections.append(_section(SHT_GNU_VERNEED, verneed_at, len(verneed), link=1, info=1, align=4))
    body += b''.join(sections)
    body[:64] = (b'\x7fELF' + bytes([2, 1, 1]) + bytes(9)
                 + struct.pack('<HHIQQQIHHHHHH', 3, 62, 1, 0, 0, sections_at, 0, 64, 0, 0, 64, len(sections), 0))
    return bytes(body)
