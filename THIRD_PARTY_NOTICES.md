# Third-party notices

Crabploy's own code is MIT ([LICENSE](LICENSE)). This file lists third-party material that ships in this repository, the docs site or the binaries, with the notices its licenses ask for.

- Rust crates compiled into `crabploy` and `crabployd`: [THIRD_PARTY_LICENSES_RUST.md](THIRD_PARTY_LICENSES_RUST.md) (generated).
- npm packages bundled into the dashboard that `crabployd` serves: [THIRD_PARTY_LICENSES_UI.md](THIRD_PARTY_LICENSES_UI.md) (generated).

Regenerate both with `just third-party-licenses` after changing dependencies.

---

## Dashboard components

Some dashboard source files come from the Fluid Functionalism component registry (https://github.com/mickadesign/fluid-functionalism), installed with the shadcn CLI and then changed: `ui/src/components/ui/tabs.tsx`, `ui/src/components/fluid-hover-highlight.tsx`, `ui/src/hooks/use-fluid-hover.ts` and helpers in `ui/src/lib/` (`springs.ts`, `shape-context.tsx`, `size-context.tsx`, `icon-context.tsx`, `type-scale.ts`, `font-weight.ts`, `utils.ts`). License:

```
MIT License

Copyright (c) 2026 Micka Touillaud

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
```

## Template gallery data

The template list on the docs site (`docs-site/docs/[static]/templates/templates.json` and `docs-site/docs/_data/templates.ts`: names, descriptions, categories) is generated from https://github.com/Dokploy/templates, under this license:

```
MIT License

Copyright (c) 2024 Dokploy and Carlos Ortiz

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
```

## Interface sounds on the docs site

`docs-site/vendor/cuelume-0.2.10.js` is cuelume 0.2.10, MIT, Copyright (c) 2026 Daniel Belyi. Its license is next to it in `docs-site/vendor/cuelume-0.2.10.LICENSE.txt`.

## Fonts used by the docs site and landing page

- **Rethink Sans** (variable), Copyright 2022 The Rethink Sans Project Authors (https://github.com/hans-thiessen/Rethink-Sans). SIL Open Font License 1.1.
- **Fragment Mono** (regular), Copyright 2022 The Fragment-Mono Project Authors (https://github.com/weiweihuanghuang/fragment-mono). SIL Open Font License 1.1.
- **Pixelify Sans** (variable), Copyright 2021 The Pixelify Sans Project Authors (https://github.com/eifetx/Pixelify-Sans). SIL Open Font License 1.1.

The font files are in `docs-site/docs/[static]/fonts/`, with their licence texts next to them. They come from the `@fontsource-variable` packages. The dashboard (`ui/public/fonts/`) and the dashboard prototype (`docs/design/dashboard-prototype/fonts/`) use the same files, with the same licence texts.

## App logos in the template gallery

The logos in `docs-site/docs/[static]/templates/logos/` are the real marks of Plausible, Umami, Ghost, WordPress, Directus, n8n, Grafana, Uptime Kuma, Vaultwarden, Metabase, Jellyfin, BookStack, Excalidraw, SearXNG and Adminer, taken from Simple Icons (CC0 1.0, https://github.com/simple-icons/simple-icons). The marks are trademarks of their owners and are used only to say that Crabploy can deploy those apps.

## Logos on the compare page

The marks in `docs-site/docs/[static]/logos/` identify the tools being compared. They are trademarks of their owners, and Crabploy is not affiliated with them. `docs-site/docs/[static]/logos/SOURCES.md` says where each came from and what was changed.

- `dokploy.svg`: from https://github.com/Dokploy/dokploy (`apps/dokploy/public/icon.svg`), in the part of that repository licensed under the Apache License 2.0 (https://www.apache.org/licenses/LICENSE-2.0). Changed: the theme `<style>` block removed, the fill set to black, the fixed size removed.
- `haloy.svg`: from https://github.com/haloydev/haloy (`images/haloy-logo.svg`), fixed size removed, under this license:

```
MIT License

Copyright (c) 2025 Andreas Meistad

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
```

- `kamal-mark.svg`: drawn for this project.
