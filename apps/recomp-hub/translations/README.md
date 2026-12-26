# Translations

This folder holds Recomp Hub's message catalogs in the gettext format. One catalog serves both
the Slint UI (`@tr(...)`) and the Rust code (`tr!` / `trn!` from `crates/hub-i18n`).

```
translations/
  recomp-hub.pot                      template: every English msgid, made by `tools/i18n extract`
  <lang>/LC_MESSAGES/recomp-hub.po    one catalog per language (de, es, fr, it, ...)
```

- `<lang>` is the language code (`de`, `fr`). It is the name Slint and Recomp Hub use to select
  the language.
- The file name `recomp-hub.po` is the gettext domain. Slint uses the crate name
  (`recomp-hub`) as the domain, so the name must stay exactly this.
- `apps/recomp-hub/build.rs` bundles every `<lang>/LC_MESSAGES/recomp-hub.po` into the program
  with `with_bundled_translations("translations")` and
  `DefaultTranslationContext::None`: a msgid has no implicit context, so it means the same in
  Slint and in Rust. Use an explicit context (`@tr("ctx" => "...")`) only where one English
  word needs two translations.
- Nothing here is read at run time; a change needs a rebuild.
- Other files in this folder (like this README) are ignored by the build.

How to add or update a language: see `docs/TRANSLATING.md`.
