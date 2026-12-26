# Ko-fi artwork

`rainbow-mug.png` and `bean.png` are frames of Ko-fi's animated "Rainbow mug" and "Ko-fi bean"
GIFs, made smaller and laid out as sheets: the mug cropped to the area its frames use, all 29
frames at 72x72 pixels (40 ms each); the bean every second frame at 160x193 pixels (80 ms
each). They are built into the program and shown only next to Recomp Hub's own link to its
developer's Ko-fi page (the main screen's "Buy me a coffee" and the step that shows its
address).

The artwork belongs to Ko-fi (ko-fi.com). It is not covered by Recomp Hub's GPL license: Ko-fi's
own terms for its brand material apply. Forks and other projects that reuse Recomp Hub's code
should remove it or check those terms first.

A new sheet: frames row by row, all the same size, no gaps. `Sprite` (ui/components.slint) needs
the frame count, the number of columns and one frame's size in pixels.
