import pathlib
import re
import struct
import sys

GLIBC_BASELINE = (2, 28)
SHT_STRTAB = 3
SHT_GNU_VERNEED = 0x6ffffffe
VERNEED_SIZE = 16
VERNAUX_SIZE = 16
_NUMERIC = re.compile(r'GLIBC_(\d+)\.(\d+)(?:\.(\d+))?')


class _Malformed(ValueError):
    pass


def _within(start, length, section_start, section_size):
    if start < section_start or start + length > section_start + section_size:
        raise _Malformed(f'{length} bytes at {start} fall outside the section at {section_start} of {section_size} bytes')


def _text(data, strings_start, strings_size, offset):
    if offset >= strings_size:
        raise _Malformed(f'string offset {offset} is past the {strings_size}-byte string table')
    start = strings_start + offset
    end = data.find(b'\x00', start, strings_start + strings_size)
    if end < 0:
        raise _Malformed(f'the string at {offset} runs past the end of its string table')
    return data[start:end].decode('ascii', 'replace')


def version_needs(path):
    data = pathlib.Path(path).read_bytes()
    if data[:4] != b'\x7fELF' or len(data) < 64 or data[4] != 2 or data[5] != 1:
        raise ValueError(f'{path} is not a 64-bit little-endian ELF file')
    shoff, = struct.unpack_from('<Q', data, 0x28)
    shentsize, shnum = struct.unpack_from('<HH', data, 0x3a)
    if shnum == 0:
        raise ValueError(f'{path} has no section headers, so its glibc needs cannot be read')
    try:
        return list(_needs(data, shoff, shentsize, shnum))
    except (struct.error, _Malformed) as problem:
        raise ValueError(f'{path} has a malformed ELF version table: {problem}') from problem


def _needs(data, shoff, shentsize, shnum):
    if shentsize < 64:
        raise _Malformed(f'section headers of {shentsize} bytes are too small')
    sections = [struct.unpack_from('<IIQQQQIIQQ', data, shoff + index * shentsize) for index in range(shnum)]
    for _, kind, _, _, offset, size, link, count, _, _ in sections:
        if kind != SHT_GNU_VERNEED:
            continue
        _within(offset, size, 0, len(data))
        if link >= len(sections) or sections[link][1] != SHT_STRTAB:
            raise _Malformed(f'the version table links section {link}, which is not a string table')
        strings_start, strings_size = sections[link][4], sections[link][5]
        _within(strings_start, strings_size, 0, len(data))
        entry = offset
        visited = []
        for index in range(count):
            _within(entry, VERNEED_SIZE, offset, size)
            _visit(visited, entry, VERNEED_SIZE)
            _, aux_count, file_name, aux, following = struct.unpack_from('<HHIII', data, entry)
            library = _text(data, strings_start, strings_size, file_name)
            if aux_count and aux < VERNEED_SIZE:
                raise _Malformed(f'a version requirement puts its first auxiliary entry {aux} bytes in, inside itself')
            at = entry + aux
            for aux_index in range(aux_count):
                _within(at, VERNAUX_SIZE, offset, size)
                _visit(visited, at, VERNAUX_SIZE)
                _, _, _, name, aux_following = struct.unpack_from('<IHHII', data, at)
                yield library, _text(data, strings_start, strings_size, name)
                _check_link(aux_following, aux_index == aux_count - 1, VERNAUX_SIZE, 'auxiliary entry')
                at += aux_following
            _check_link(following, index == count - 1, VERNEED_SIZE, 'version requirement')
            entry += following


def _visit(visited, start, length):
    for seen_start, seen_length in visited:
        if start < seen_start + seen_length and seen_start < start + length:
            raise _Malformed(f'the record at {start} overlaps the one at {seen_start}')
    visited.append((start, length))


def _check_link(following, last, record_size, what):
    if last and following != 0:
        raise _Malformed(f'the last {what} links {following} bytes on instead of ending the chain')
    if not last and following < record_size:
        raise _Malformed(f'a {what} links {following} bytes on, inside itself')


def dotted(version):
    return '.'.join(str(part) for part in version)


BUILD_ADVICE = 'build it with scripts/linux/build-gpui.sh'


def required_glibc(path, advice=BUILD_ADVICE):
    versions = []
    for _, name in version_needs(path):
        if not name.startswith('GLIBC_'):
            continue
        numeric = _NUMERIC.fullmatch(name)
        if numeric is None:
            raise ValueError(f'{path} needs {name}, which glibc {dotted(GLIBC_BASELINE)} does not provide: {advice}')
        versions.append(tuple(int(part) for part in numeric.groups() if part is not None))
    return max(versions, default=None)


def check(path, baseline=GLIBC_BASELINE, advice=BUILD_ADVICE):
    needed = required_glibc(path, advice)
    if needed is not None and needed > baseline:
        raise ValueError(f'{path} needs glibc {dotted(needed)}, newer than the {dotted(baseline)} the Linux packages '
                         f'promise (RHEL 9 has 2.34): {advice}')


if __name__ == '__main__':
    if len(sys.argv) < 2 or sys.argv[1] in ('-h', '--help'):
        print(f'usage: glibc_baseline.py <ELF file>...\n\nFails when a file needs a glibc newer than {dotted(GLIBC_BASELINE)} '
              f'or any glibc version tag that is not a plain GLIBC_X.Y.',
              file=sys.stderr if len(sys.argv) < 2 else sys.stdout)
        sys.exit(64 if len(sys.argv) < 2 else 0)
    try:
        for name in sys.argv[1:]:
            check(name)
    except ValueError as problem:
        print(f'glibc_baseline.py: {problem}', file=sys.stderr)
        sys.exit(1)
