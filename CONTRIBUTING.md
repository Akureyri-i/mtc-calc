# Contributing

Thanks for helping with MTC Calculator. 中文玩家也可以在 QQ 反馈群 578437313 反馈问题和建议（见 [README](README.zh-CN.md)）。

## Reporting a problem

Create a problem report in the calculator (the gear on the panel, then *Create report* in the Problem report row; or right-click the notification area icon) and open an issue with the [problem report form](https://github.com/Akureyri-i/mtc-calc/issues/new?template=bug_report.yml), attaching the zip. The report holds the log of the last minutes and, with *Screenshots* ticked, the parts of the screen the calculator reads; see [PRIVACY.md](PRIVACY.md) for what is in it.

Security problems go to the [private report form](https://github.com/Akureyri-i/mtc-calc/security/advisories/new), not to a public issue; see [SECURITY.md](SECURITY.md).

## Suggestions

Use the [suggestion form](https://github.com/Akureyri-i/mtc-calc/issues/new?template=feature_request.yml) and describe the situation in the game where you miss the feature. The calculator only reads the game's picture: it does not read the game's memory and never sends input to the game, and suggestions that need either are not taken up.

## How pull requests are handled

This repository is the source as published with each release, one snapshot per release, brought in by one pull request from the maintainers. Other pull requests are therefore not merged here: an accepted change is applied in the development repository, ships in the next release, is credited in that release's notes, and the pull request is then closed with a link to the release. Small, focused pull requests are the easiest to take over.

## Translations

The interface text is in language files under `crates/mtc-overlay/lang/`: a JSON object of key to text, `en.json` for English and `zh-CN.json` for Chinese.

- Copy `en.json` to a file named after the language's code (for example `ja.json`), set `language.name` to the language's own name and translate the texts. Keys you leave out are shown in English.
- Keep placeholders such as `{0}` as they are, and keep the game's own words in English as the game shows them: charges, shell and gun names, key letters.
- Check the file with `python -I tools/build/check_lang.py` and open a pull request.

Before a new language ships, its texts are checked for fit in the panels on recorded games.

## Building and testing

See [Building from source](README.md#building-from-source). `cargo test --release` runs the tests; those that need recorded gameplay skip themselves when the recordings are not on the machine. Pull requests are built and tested on GitHub's machines.

A build made from changed source works like any other, but the statistics server does not take its records: they would no longer all come from one program. See [PRIVACY.md](PRIVACY.md).

Code, comments and commit messages are in English. Comments say what the code does and why.
