SOUND
Set node.audio.file for a separate sound source. For its fields, see
vork help field node.audio.

Supported node paints and material bindings play the first movie audio stream
on the picture clock, including image.time. It must be decodable mono or stereo.
Frame sequences, movies without audio, and compositor-only movies are silent.
Remove redundant audio.file to avoid doubling.
audio.gain is keyable linear gain over node and children. Set it to 0 to mute
the subtree. Clock speed changes pitch. Held clocks are silent.
--no-audio omits the MP4/MOV audio track but keeps audio-driven animation and WAV.
MP4 carries AAC. MOV carries PCM. --out sound.wav writes 48 kHz stereo float PCM
without a GPU. Use --frame-start/--frame-end for a range. Render WAV and picture
separately. Read sound with vork help ask.
