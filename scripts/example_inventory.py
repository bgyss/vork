"""Read the shared archive and development package example inventory."""


def parse_example_payload(text):
    entries = []
    seen = set()
    for number, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith('#'):
            continue
        parts = line.split('/')
        allowed = (parts[0] == 'examples' and len(parts) > 1
                   or parts[:2] == ['skills', 'vork'] and len(parts) > 2)
        if (not allowed or any(part in ('', '.', '..') for part in parts)
                or line.strip() != line or any(char in line for char in '\\:\0')):
            raise ValueError(f'invalid example payload path at line {number}: {line!r}')
        if line in seen:
            raise ValueError(f'duplicate example payload path at line {number}: {line!r}')
        seen.add(line)
        entries.append(line)
    return entries
