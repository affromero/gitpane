# Interface languages

Back to [README](../README.md).

Gitpane starts in English. Choose `zh-TW` for Traditional Chinese or `auto`
to follow your system.

## Choosing a language

| Interface | How to switch |
| --- | --- |
| Terminal | Press `L` to save a choice, or set `[ui] language` in `config.toml`. A custom binding on `L` takes precedence. |
| One terminal session | Run `gitpane --lang zh-TW`. Saving an unrelated setting keeps your previous language on disk. |
| VS Code | Set `gitpane.language`. Open views reload when the display language changes. |

In the terminal, `auto` uses the first nonempty variable among `LC_ALL`,
`LC_MESSAGES` and `LANG`. In VS Code, it follows the editor's display language.
Unsupported languages use English. If the terminal picker cannot save your
choice, it shows the error in the previous language and keeps that setting.

## Scope

Gitpane translates menus, labels, shortcuts and status messages. Commands,
Git data, paths and user text retain their original values.

- `--help`, `update`, `themes`, `diagnostic`, startup errors, logs and the VS Code
  output channel use English.
- Git, `gh`, multiplexers and `gitpane serve` supply their own messages.
  Gitpane preserves those messages even inside a translated sentence.
- Internal protocol errors, request lifecycle errors and diagnostics about
  invalid launch commands or placement values use English.
- Some open views keep an existing error in its original language until the
  next refresh.
- VS Code uses its own display language for command names, setting descriptions
  and view titles.

## Adding a language

1. Copy `src/i18n/locales/en.toml` to `<tag>.toml` in the same directory.
   Translate the values and add the tag, display name and aliases to
   `LOCALES` in `src/i18n/mod.rs`.
2. In `vscode-extension/src/i18n/locales/`, copy `en.json` to `<tag>.json`
   and `views/en.json` to `views/<tag>.json`. Translate both files.
3. Add the tag and aliases to `ALIASES` in `vscode-extension/src/i18n/index.js`.
   Both interfaces match a tag exactly. Use lowercase aliases for regional
   variants. For example, adding `fr` as an alias in both places lets
   `auto` select French for `fr-FR` and `fr-CA`.
4. In `vscode-extension/package.json`, add the same choice to `enum`,
   `enumItemLabels` and `enumDescriptions` under `gitpane.language`.
   Keep the entries in the same order. Add the description key
   `setting.language.<tag>` to each `package.nls*.json` file.
5. Translate `vscode-extension/package.nls.json` for VS Code menus. Use a
   lowercase locale in the filename, such as `package.nls.zh-tw.json`.

Keep `{placeholder}` names unchanged. You can reorder them. Languages with
a singular form use `.one` and `.other`. Other languages use only `.other`.
Tests check catalog registration, source keys, placeholders and packaged files.
Missing text falls back to English and then to the key itself.

Use literal keys with `t!("key")` or `t_count!("key", count)` in Rust and
`t('key')` or `tn('key', count)` in JavaScript. Webview scripts have access only
to keys that start with `view.`. In the terminal, use `text_width` to measure
and truncate labels in display cells.
