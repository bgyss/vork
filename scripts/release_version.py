"""Release version spelling shared by metadata generation and verification."""
import re

NUMBER = r'(?:0|[1-9][0-9]*)'
STABLE_PATTERN = rf'{NUMBER}\.{NUMBER}\.{NUMBER}'
CHANNELS = {'internal': '.dev', 'alpha': 'a', 'beta': 'b', 'rc': 'rc'}
RELEASE_PATTERN = re.compile(rf'({STABLE_PATTERN})(?:-dev|-({"|".join(CHANNELS)})\.({NUMBER}))?')


def pep440(version):
    match = RELEASE_PATTERN.fullmatch(version)
    if not match:
        raise ValueError('workspace version must be X.Y.Z, X.Y.Z-dev or X.Y.Z-{internal,alpha,beta,rc}.N')
    base, channel, serial = match.groups()
    if channel:
        return base + CHANNELS[channel] + serial
    return base + '.dev0' if version.endswith('-dev') else base
