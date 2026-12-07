# Security

## Reporting a problem

Please report security problems privately through the [report form](https://github.com/Akureyri-i/mtc-calc/security/advisories/new) (Security tab, *Report a vulnerability*), not in a public issue. The report is seen only by the maintainers until a fix is out.

Only the latest release is fixed; a fix ships as a new version.

## What is in scope

- The released program `MTC-Calculator.exe` and the source in this repository.
- What the program reads and sends, as described in [PRIVACY.md](PRIVACY.md): the Roblox window's picture, the keys it uses while Roblox is in front, the map and ammunition data it downloads, and, when statistics are on, the records it sends to `stats.mtc-calc.dev`.

The game itself, Roblox and the services the program downloads from are not in scope; report problems there to their owners.

## Checking a download

Releases are built by the [release workflow](.github/workflows/release.yml) from the tagged commit, with a build provenance attestation, and can be rebuilt byte for byte; see [Checking a download](README.md#checking-a-download).
