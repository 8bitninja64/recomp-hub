# Translating Recomp Hub

Recomp Hub's interface text is English in the sources and translated through gettext catalogs
in `apps/recomp-hub/translations/` (layout: `translations/README.md`). One catalog serves both
the Slint window (`@tr(...)`) and the Rust code (`tr!` / `trn!` from `crates/hub-i18n`).

## State of the shipped languages

German (`de`), French (`fr`), Spanish (`es`) and Italian (`it`) are complete (every message has a
translation) but **machine-drafted and not yet reviewed by native speakers**. Reviews are very
welcome: change the `msgstr` lines and keep the glossary at the top of the file consistent.

Not translated, by design: text from a game's manifest (labels, help, option rows), the English
detail of errors from the core crates (shown after a translated lead sentence), log files, the
brand name, controller brand names and key caps.

## Commands

All local and offline:

```
cargo run -p hub-i18n-tool -- extract       # write translations/recomp-hub.pot from the sources
cargo run -p hub-i18n-tool -- merge         # extract, then update every .po (new messages empty)
cargo run -p hub-i18n-tool -- check         # what CI checks (also run by `cargo test`)
cargo run -p hub-i18n-tool -- pseudo OUT    # write a pseudo-locale catalog to OUT
```

`check` fails on a stale msgid, a placeholder that differs between msgid and msgstr, a wrong
number of plural forms or a partly filled plural, a wrong `Language` / `Plural-Forms` header, a
`.pot` that is out of date with the sources, and a catalog folder hub-i18n does not embed (or the
reverse). Untranslated messages are reported as counts, not failures.

## Rules for translators

- Keep every placeholder exactly: `{name}`, `{}`, `{0}`, `{n}`. Literal braces are `{{` / `}}`.
- Fill every plural form the language's `Plural-Forms` header asks for (`n != 1` for de, es,
  it; `n > 1` for fr).
- A message marked `#, fuzzy` or left empty shows the English text.
- `#.` lines are notes from the developers (where a word is inserted, what a word means);
  `#:` lines say where the message is used.
- Use the glossary at the top of the language's `.po` file. "Recomp Hub", Steam, Steam Deck,
  SteamOS and AppImage are never translated.
- Keep button labels short (the design aims at at most about 30% longer than English). Values
  and hints wrap; very long button labels can still crowd narrow layouts.

## Glossary

The full glossary of each language is the comment block at the top of its `.po` file. The main
choices of the drafts, which a reviewer may change (then change every message that uses the
word):

| English | de | fr | es | it |
| --- | --- | --- | --- | --- |
| Play | Spielen | Jouer | Jugar | Gioca |
| Safe Mode | Abgesicherter Modus | Mode sans échec | Modo seguro | Modalità provvisoria |
| mods / Removed mods | Mods / Entfernte Mods | mods / Mods retirés | mods / Mods quitados | mod / Mod rimossi |
| Recomp Options | Recomp-Optionen | Options Recomp | Opciones de Recomp | Opzioni Recomp |
| update | Update | mise à jour | actualización | aggiornamento |
| setup | Einrichtung | configuration | configuración | configurazione |
| diagnostics | Diagnose | diagnostic | Diagnóstico | Diagnostica |
| controller | Controller | manette | mando | controller |
| Address the player as | du | vous | tú | tu |
| Keys | Strg, Umschalt, Rücktaste, Leertaste | Ctrl, Maj, Retour arrière, Espace | Ctrl, Mayús, Retroceso, Espacio | Ctrl, Maiusc, Backspace, Spazio |

Never translated in any language: Recomp Hub, Steam, Steam Deck, SteamOS, AppImage, controller
brand names (Xbox, PlayStation, Nintendo) and the key caps of the prompt bar ("Enter", "Esc").

Known review items: French uses plain spaces before `: ; ? %` where French typography wants
no-break spaces; Spanish is the Spain variant.

## Adding a language

1. Create `apps/recomp-hub/translations/<code>/LC_MESSAGES/recomp-hub.po` with the header
   (`Language: <code>`, `Plural-Forms` of the language, UTF-8) and a glossary comment.
2. Add the language to `LANGUAGES` and `EMBEDDED` in `crates/hub-i18n/src/lib.rs` and, if its
   plural rule is new, to `crates/hub-i18n/src/plural.rs`.
3. Run `merge`, translate, run `cargo test -p hub-i18n-tool`.

## Checking the layout

The layout snapshots (`cargo test -p recomp-hub ui_harness`) render every screen in English,
German and the pseudo-locale into `target/ui-snapshots/<locale>/`. Other languages:
`RECOMP_HUB_SNAPSHOT_LOCALES=fr,es,it cargo test -p recomp-hub ui_harness::snapshots`.

The pseudo-locale (`x-pseudo`: accented, about 40% longer, in brackets) shows text that is not
translated and tight layouts. Run the program with `RECOMP_HUB_PSEUDO_LOCALE=1` to see it; it is
never offered in the language list.
