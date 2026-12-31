# What the window is drawn with

- `HankenGrotesk-*.ttf`: Hanken Grotesk, under the SIL Open Font License (`HankenGrotesk-OFL.txt`). Cut from the variable font in `google/fonts` at the weights 400, 500 and 600 with `fontTools.varLib.instancer`. All its digits have the same width, so times and doses line up, and it has the `µ` of µg. For letters that it does not have, such as Cyrillic ones, the fonts of the system are used.
- `lucide.ttf`: only the icons that `kit::icon` names, from `lucide-static` 1.98.0, without the ligatures, and with the left bearing of each icon set to where it begins, which the original has as 0 (`lucide-LICENSE.txt`).
- `icon.png`: `apps/icon/icon.svg`, 128 pixels wide.
