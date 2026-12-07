import json
import sys
from .._engine import run_engine


def build(builder, scene, options):
    reply = run_engine(['sim', builder, '-', '--inline'], text=True, capture_output=True,
                       input=json.dumps({'scene': scene, 'options': options}, allow_nan=False))
    if reply.returncode:
        raise ValueError(reply.stderr.strip())
    if reply.stderr and sys.stderr is not None:
        sys.stderr.write(reply.stderr)
    response = json.loads(reply.stdout)
    scene.update(response['scene'])
    return response['result']
