# Third-party attribution — `linchpin-editor`

## Browser script

`assets/editor.js` is built with esbuild 0.28.2 (MIT, not shipped) from
`assets/editor-src/` and the packages in `assets/package-lock.json`. The main
packages are Tiptap 3.35.4 (MIT), ProseMirror (MIT) and parse5 8.0.0 (MIT).
[`assets/THIRD-PARTY-NOTICES.txt`](assets/THIRD-PARTY-NOTICES.txt) has the
version and full licence of each package in the script. The build writes it.
`puppeteer-core` 26.3.0 (Apache-2.0) is for the browser test only.

## Rust dependencies

`html5ever` 0.40.1 is the only direct third-party dependency. It parses the
HTML. Generated with:

```
cargo tree -p linchpin-editor -e normal --prefix none --format '{p}||{l}||{r}'
```

| Crate | Version | Licence | Source |
|---|---|---|---|
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | https://github.com/rust-lang/cfg-if |
| html5ever | 0.40.1 | MIT OR Apache-2.0 | https://github.com/servo/html5ever |
| libc | 0.2.191 | MIT OR Apache-2.0 | https://github.com/rust-lang/libc |
| lock_api | 0.4.14 | MIT OR Apache-2.0 | https://github.com/Amanieu/parking_lot |
| log | 0.4.35 | MIT OR Apache-2.0 | https://github.com/rust-lang/log |
| markup5ever | 0.40.0 | MIT OR Apache-2.0 | https://github.com/servo/html5ever |
| memchr | 2.8.4 | Unlicense OR MIT | https://github.com/BurntSushi/memchr |
| new_debug_unreachable | 1.0.6 | MIT | https://github.com/mbrubeck/rust-debug-unreachable |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 | https://github.com/Amanieu/parking_lot |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 | https://github.com/Amanieu/parking_lot |
| phf | 0.14.0 | MIT | https://github.com/rust-phf/rust-phf |
| phf_shared | 0.14.0 | MIT | https://github.com/rust-phf/rust-phf |
| precomputed-hash | 0.1.1 | MIT | https://github.com/emilio/precomputed-hash |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 | https://github.com/bluss/scopeguard |
| siphasher | 1.0.5 | MIT OR Apache-2.0 | https://github.com/jedisct1/rust-siphash |
| smallvec | 1.16.7 | MIT OR Apache-2.0 | https://github.com/smallvec/smallvec |
| string_cache | 0.11.0 | MIT OR Apache-2.0 | https://github.com/servo/string-cache |
| tendril | 0.5.1 | MIT OR Apache-2.0 | https://github.com/servo/html5ever |
| web_atoms | 0.3.0 | MIT OR Apache-2.0 | https://github.com/servo/html5ever |

`serde_json` is for tests only.
