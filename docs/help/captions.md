CAPTIONS
For a first motion-graphics clip, see vork help 2d.
Use STEP keys on node.content. Key cue text at its start and "" at its end.
At a shared boundary key only the incoming text. If the first cue starts after
zero, key "" at zero.

Write SRT milliseconds as "ms/1000" seconds. Cue times are independent of FPS; for local clocks see vork help sequences. A cue appears/disappears on the first
frame at or after its start/end. Use white-space: pre-line to keep explicit breaks;
width wraps the text. Find the bundled Aileron-Bold.otf in the vork install's
examples/2d/assets/, or use your own scene-relative .ttf/.otf files. For repeatable emoji,
include a colour face in the font list, e.g. ["CaptionSans.ttf","NotoColorEmoji.ttf"]. Canvas tries the base character's font
list in order for the complete sequence, then a fallback colour face. The chosen
artwork supplies advance and visible glyph animation bounds.

Use examples/animation-recipes/captions.py from the source checkout to generate
a scene with one text node and STEP track. Pass a UTF-8 SRT file as its only
argument (BOM/CRLF accepted) and save the JSON from stdout. The script preserves
line breaks and literal markup, clears gaps,
and rejects malformed, nonpositive, unordered or overlapping cues. Use separate positioned
nodes, each with its own track, for overlapping speakers. Fields: vork help text.
