# Third-party notices

The app's code is GPL-3.0-only (see the repository `LICENSE`). The assets below keep
their own licences.

## Stremio icons (`ui/icons/*.svg`)

- Source: `@stremio/stremio-icons` 5.16.0, https://github.com/Stremio/stremio-icons
- Author named by the package: Smart Code Ltd.
- Licence: MIT, as declared in the package's `package.json` on npm. The GitHub repository has no
  `LICENSE` file and the package states no copyright year, so none is given here.
- 38 of the 138 icons. In 29 of them the only change is that `currentcolor` is written `currentColor`,
  because the lowercase form drew no strokes in the Slint window. The other 9 are unmodified.
  `reddit.svg` and `link.svg` were copied out of the deployed site's own markup for its share
  dialog, which draws them from this same package.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Stremio colours (`ui/theme.slint`)

- Source: `@stremio/stremio-colors` 5.2.0, https://github.com/Stremio/stremio-colors
- Author named by the package: Smart Code Ltd. Licence: MIT, as declared in `package.json`
  (same terms as above).
- The HSL values in `colors.json` are converted to hex.

## Plus Jakarta Sans (`ui/fonts/`)

- Source: https://github.com/tokotype/PlusJakartaSans (variable TrueType build `PlusJakartaSans.ttf`,
  `wght` axis 200–800, matching `stremio-web`'s `assets/fonts/PlusJakartaSans.ttf`).
- Copyright 2020 The Plus Jakarta Sans Project Authors.
- Licence: SIL Open Font License 1.1. The full text is in `ui/fonts/OFL.txt`.
- The variable TrueType file is unmodified.

## stremio-web (layout, styles and assets taken into `ui/`)

- Source: https://github.com/Stremio/stremio-web. Its source files carry the line
  `Copyright (C) 2017-2026 Smart code 203358507` (the end year differs per file).
- What upstream says about its licence, checked on 2026-10-14 at commit `9d1d526`:
  - `LICENSE.md` is the GNU GPL version 2 text.
  - `package.json` has `"license": "gpl-2.0"`. The README says "Released under the GPL-2.0 license".
  - None of the 677 source files has a licence grant in its header, only the copyright line.
    No file says "only" and no file says "or later".
- Position taken by this project: upstream is **GPL-2.0 or later**, because it names version 2 and
  never restricts it to that version. The "any later version" clause of GPL-2.0 then lets this
  project use the code under **GPL-3.0 or any later version**, which fits this repository's
  GPL-3.0 licence.
- This position is **not confirmed by Smart Code**. The text above does not state "or later" either.
  If upstream says it is GPL-2.0-only, this position is wrong and the files taken from stremio-web
  must be removed or relicensed with Smart Code's permission.
- Every file taken from stremio-web keeps upstream's copyright line and names its source path.
- Taken so far: `ui/board.slint` ports the layout numbers of `src/components/MetaRow/styles.less`,
  `src/components/MetaItem/styles.less`, `src/routes/Board/styles.less` and the root values in
  `src/App/styles.less` (poster ratios, font-size steps, breakpoints), and the row title format of
  `catalogTitle` in `src/common/useTranslate.js` (without translations). It is hand-written Slint.
  No upstream file is copied verbatim.
- `ui/images/empty.png` is copied byte for byte from the deployed site,
  `https://web.stremio.com/images/empty.png`, on 2026-10-22. It is the one asset taken verbatim, and
  the licence position above covers it.

## Material Icons (`ui/icons/install-addons.svg`)

- Source: Material Icons 4 (`extension`, filled), https://github.com/google/material-design-icons
- Copyright Google LLC. Licence: Apache License 2.0, http://www.apache.org/licenses/LICENSE-2.0
- Taken because stremio-web's own jigsaw icon is drawn on a 512 grid and fills in at the 2rem the
  Addons button draws it at, reading as a blob. This one is drawn on a 24 grid for that size. It is
  the only icon here that does not come from `@stremio/stremio-icons`.

## Big Buck Bunny still (`ui/images/subtitles_preview.jpg`)

- Source: Big Buck Bunny (2008), 00:01:25, Blender Foundation / https://peach.blender.org/
- Copyright (c) 2008 Blender Foundation. Licence: Creative Commons Attribution 3.0 (CC BY 3.0),
  https://creativecommons.org/licenses/by/3.0/
- Taken from stremio-web (`assets/images/subtitles_preview.jpg`) for the Settings subtitles preview.

## Video Enhancer GLSL shaders (`assets/shaders/*.glsl`)

- **Anime4K** (`Anime4K_Clamp_Highlights.glsl`, `Anime4K_Restore_CNN_M.glsl`, `Anime4K_Upscale_CNN_x2_M.glsl`, `Anime4K_Restore_CNN_L.glsl`, `Anime4K_Upscale_CNN_x2_L.glsl`, `Anime4K_Restore_CNN_VL.glsl`, `Anime4K_Upscale_CNN_x2_VL.glsl`, `Anime4K_AutoDownscalePre_x2.glsl`, `Anime4K_AutoDownscalePre_x4.glsl`):
  - Source: https://github.com/bloc97/Anime4K (v4.0.1)
  - Copyright (c) 2019-2021 bloc97. Licence: MIT License (`AutoDownscalePre` files are Unlicense).
- **Adaptive Sharpen** (`adaptive-sharpen.glsl`):
  - Source: https://gist.github.com/igv/8a77e4eb8276753b54bb94c1c50c317e (2021-10-17)
  - Copyright (c) 2015-2021, bacondither. All rights reserved. Licence: BSD 2-Clause License.

```text
Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:
1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer in this position and unchanged.
2. Redistributions in binary form must reproduce the above copyright notice, this
   list of conditions and the following disclaimer in the documentation and/or
   other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE AUTHORS "AS IS" AND ANY EXPRESS OR IMPLIED
WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT
SHALL THE AUTHOR BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT
OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT,
STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY
WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH
DAMAGE.
```
- **FSRCNNX** (`FSRCNNX_x2_8-0-4-1.glsl`, `FSRCNNX_x2_16-0-4-1.glsl`):
  - Source: https://github.com/igv/FSRCNN-TensorFlow (1.1)
  - Copyright (C) 2017-2021 igv. Licence: GNU Lesser General Public License v3.0 or later (LGPL-3.0-or-later).
- **KrigBilateral & SSimSuperRes** (`KrigBilateral.glsl`, `SSimSuperRes.glsl`):
  - Source: https://gist.github.com/igv/a015fc885d5c22e6891820ad89555637 and https://gist.github.com/igv/2364ffa6e81540f29cb7ab4c9bc05b6b
  - Author: Shiandow. Licence: GNU Lesser General Public License v3.0 or later (LGPL-3.0-or-later).
- **RAVU-Lite AR** (`ravu-lite-ar-r3.glsl`):
  - Source: https://github.com/bjin/mpv-prescalers (`ravu-lite-ar-r3.hook`)
  - Licence: GNU Lesser General Public License v3.0 or later (LGPL-3.0-or-later).

