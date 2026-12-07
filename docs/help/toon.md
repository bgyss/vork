NON-PHOTOREAL / TOON SHADING
A toon surface stage defines a diffuse material. The lit
stage takes the luminance of Lighting.color, chooses a band and returns a flat
colour with unlit(). For bands driven by scene lights and their shadows, use
Lighting.direct. See vork help programs --all.

Use std/final or derive a previs profile with
<!-- help-example previs-profile -->
{"version":1,"base":"std/previs","shading":"material","fragment":null}.
<!-- /help-example -->

For ink outlines, make a one-pixel edge mask in a compositor step. Use
compositor_load to compare neighbouring object_index values for silhouettes
and depth or view_normal for creases. Read the mask in a second step and dilate it with a disk in pixel
space. Take the maximum of the nearby mask values weighted by a smooth falloff
across the disk's rim. Use that value as ink opacity over the beauty image.
The soft rim smooths the stroke even when the input channels have one value
per pixel. See vork help compositor --all for channel bindings.
