#!/usr/bin/env python3
"""Generate five smoke and fire scenes using the vork Python SDK."""
import argparse
import json
from pathlib import Path

import vork

LOOKS = {
    'campfire': dict(size=(2.4, 3.6, 2.4), dims=(32, 48, 32), bottom=0.,
                     radius=.28, rate=(.9, 5200., 3.), cooling=1.6, buoyancy=.003,
                     burn=4., extinction=1.6, emission=18.),
    'candle': dict(size=(.18, .36, .18), dims=(24, 48, 24), bottom=.18,
                   radius=.016, rate=(.03, 18000., 8.), cooling=6., buoyancy=.00015,
                   burn=14., extinction=4., emission=300.),
    'explosion-puff': dict(size=(4., 4., 4.), dims=(40, 40, 40), bottom=0.,
                           radius=.85, rate=(20., 17000., 0.), cooling=1.8, buoyancy=.003,
                           burn=0., extinction=1.8, emission=18.),
    'chimney-smoke': dict(size=(2.4, 4.8, 2.4), dims=(24, 48, 24), bottom=1.,
                          radius=.22, rate=(3., 650., 0.), cooling=.3, buoyancy=.008,
                          burn=0., extinction=2., emission=0.),
    'ground-fog': dict(size=(6., 2., 6.), dims=(48, 16, 48), bottom=0.,
                       radius=2., rate=(2.1, 0., 0.), cooling=0., buoyancy=0.,
                       burn=0., extinction=2., emission=0.),
}


def simulation(c, look):
    size = c['size']
    origin = (-size[0] / 2, c['bottom'], -size[2] / 2)
    scene = {'version': 2, 'nodes': [], 'programs': {}}
    source = {'rate': c['rate']}
    callbacks = {}
    source_program = {'explosion-puff': 'puff', 'ground-fog': 'fog'}.get(look)
    if source_program:
        source = {'program': source_program}
    if look == 'campfire':
        callbacks['force'] = {'program': 'swirl'}
    for name in (source_program, 'swirl' if callbacks else None):
        if name:
            scene['programs'][name] = {
                'source': Path(__file__).with_name(name + '.slang').read_text(encoding='utf-8'),
            }
    power = c['emission']
    vork.sim.smoke(scene, name='gas', dt=1/120, seed=19,
                   domain=dict(origin=origin, size=size, resolution=c['dims']),
                   source=source, radius=c['radius'], cooling_rate=c['cooling'],
                   burn_rate=c['burn'], buoyancy=c['buoyancy'], extinction=c['extinction'],
                   turbulence={'candle': .04, 'ground-fog': 0.}.get(look, .8),
                   emission=[power, power*4/18, power*.35/18], **callbacks)
    # Callback controls are authored on the scheduled materials.
    if source_program:
        scene['materials']['gas_source_0']['inputs'].update(radius=c['radius'], rate=c['rate'])
    if look == 'campfire':
        scene['materials']['gas_forces']['inputs'].update(radius=c['radius'], strength=.8, buoyancy=c['buoyancy'])
    return scene


def document(look):
    c=LOOKS[look]; size=c['size']; bottom=c['bottom']
    scene=simulation(c,look)
    luminous=c['emission'] > 0
    scene['materials']['ground']=dict(inputs=dict(base_color=[.12,.14,.17],specular_weight=.2,specular_roughness=.5))
    scene['materials']['prop']=dict(inputs=dict(base_color=[.12,.065,.035],specular_weight=.25))
    def box(name,position,scale,material='prop'):
        return dict(type='mesh',name=name,geometry=dict(std='box',size=scale),translation=position,materials=[material])
    focus,distance={'campfire':(.55,2.),'candle':(.15,.3),'explosion-puff':(1.4,3.),'chimney-smoke':(1.65,2.6),'ground-fog':(.3,4.5)}[look]
    target=[0,focus,0]
    nodes=scene['nodes']
    nodes.append(box('floor',[0,-.025,0],[size[0]*4,.05,size[2]*4],'ground'))
    if look=='campfire':
        nodes += [box('log-a',[0,.08,0],[.85,.16,.16]),box('log-b',[0,.18,0],[.16,.16,.85])]
    elif look=='candle':
        scene['materials']['prop']['inputs']['base_color']=[.75,.62,.35]
        nodes += [dict(type='mesh',name='wax',geometry=dict(std='cylinder',radius=.035,height=.18),translation=[0,.09,0],materials=['prop']),box('wick',[0,.185,0],[.004,.02,.004])]
    elif look=='chimney-smoke':
        nodes += [box('chimney',[0,.5,0],[.42,1.,.42])]
    elif look=='ground-fog':
        nodes += [box('stone-a',[-1,.22,.5],[.6,.44,.55]),box('stone-b',[1,.13,-.4],[.8,.26,.6])]
    nodes += [dict(type='camera',name='camera',translation=[distance*.85,target[1]+distance*.3,distance*1.6],target=target,
                   material=dict(program='std/camera',inputs=dict(lens=45))),
              dict(type='light',name='key',shape='point',translation=[-distance,distance*1.8,distance],energy=distance*distance*(25 if luminous else 120),radius=0),
              dict(type='light',shape='environment',energy=.04 if luminous else .15)]
    scene.update(version=2,nodes=nodes,composition=dict(space='3d',view=dict(program='std/standard')),
                 render=dict(camera='camera',resolution=[640,480],fps=24,duration=3))
    return scene


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--look',choices=list(LOOKS))
    args=parser.parse_args();args.output.mkdir(parents=True,exist_ok=True)
    for name in [args.look] if args.look else LOOKS:
        (args.output/(name+'.json')).write_text(json.dumps(document(name),separators=(',',':'))+'\n', encoding='utf-8')

if __name__=='__main__':main()
