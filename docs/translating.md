# Adding a language

All texts are in the folder [`locales`](../locales), one file for each language. There is nothing to change in the code.

1. Copy `locales/en.txt` to a file named by the language code, for example `locales/de.txt`.
   Use codes like `de`, `fr` or `pt-BR`.
2. Translate the text after `=`. Keep the key before it.
3. Set `language` to the name of the language in that language, for example `Deutsch`.
4. Build Svif and choose the language in the menu Settings → Language, or in System Settings →
   General → Language & Region → Applications.

```
# English                          # German
to_trash = Move to Trash           to_trash = In den Papierkorb legen
position = {index} of {count}      position = {index} von {count}
```

- Words in braces are replaced with values. Keep all of them, in any order.
- `date` is the only exception, use the parts your language needs: `{d}`, `{m}`, `{y}`, and `{dd}`, `{mm}`
  with two digits.
- Keep `…` where the English text has it and do not add it elsewhere. The program adds it to menus and buttons,
  together with shortcuts such as `(C)`.
- Texts beginning with `NS` are shown by macOS when it asks for access to a folder.
- Some places are narrow. Short texts are better, mainly in the sections about cropping and help.

A mistake, such as an unknown key or a lost `{count}`, stops the build with the file and the line. A missing text
is only a warning and stays in English, so you can translate step by step.
