#!/usr/bin/env python3
"""Tiny NanoVDB 13.1 constant root-tile fixtures, no third-party dependencies.

Grid/tree/root layout: upstream nanovdb/PNanoVDB.h. The tile boundary at index
zero exercises sparse backgrounds and trilinear interpolation. Both grids have
an affine map (scale 2, translation .25), deliberately different from identity.
"""
from pathlib import Path
import struct
out=Path(__file__).resolve().parents[2]/'scenes/nodes/assets'
out.mkdir(parents=True,exist_ok=True)
for name,kind,background,value,root_size in [
 ('density',1,(.02,),(.2,),64),('color',6,(.8,.1,.1),(.1,.5,.9),96)]:
 root=736;tile=root+root_size
 data=bytearray(tile+32)
 def put(at,fmt,*values):struct.pack_into('<'+fmt,data,at,*values)
 data[:8]=b'NanoVDB1';put(16,'I',32<<21);put(20,'I',2);put(28,'I',1);put(32,'Q',len(data));data[40:40+len(name)]=name.encode()
 # Map's float and double matrices/inverses/translation/taper.
 for at,fmt in [(296,'f'),(384,'d')]:
  width=4 if fmt=='f' else 8
  for i in range(9):put(at+width*i,fmt,2. if i%4==0 else 0.)
  for i in range(9):put(at+width*(9+i),fmt,.5 if i%4==0 else 0.)
  for i in range(3):put(at+width*(18+i),fmt,.25)
  put(at+width*21,fmt,1.)
 for i,x in enumerate([.25,.25,.25,8192.25,8192.25,8192.25]):put(560+i*8,'d',x)
 put(608,'ddd',2.,2.,2.);put(632,'II',2,kind)
 put(672+24,'Q',64);put(672+52,'I',1);put(672+56,'Q',4096**3)
 put(root,'iiiiii',0,0,0,4095,4095,4095);put(root+24,'I',1)
 put(root+28,'f'*len(background),*background)
 put(tile,'QqI',0,0,1);put(tile+20,'f'*len(value),*value)
 (out/('grid-'+name+'.nvdb')).write_bytes(data)
