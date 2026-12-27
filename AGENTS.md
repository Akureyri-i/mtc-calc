# MTC Calculator

A Windows program in Rust that reads the picture of the game window and shows firing solutions over
it. The crates are under `crates/`; building and testing are described in
[README.md](README.md#building-from-source) and [CONTRIBUTING.md](CONTRIBUTING.md).

## Code Review Rules

- The program only looks at the game's picture. Flag anything that sends input to the game, reads or
  changes its memory, or keeps or sends a player's name, chat or typed text. Reading the keys and
  mouse buttons listed in `PRIVACY.md` while the game is in front is intended.
- What the statistics and the problem report hold must match `PRIVACY.md` and `PRIVACY.zh-CN.md`.
  Flag a field written to a report or sent that they do not describe.
- Showing nothing is better than showing something wrong. Flag a change that can turn a picture that
  is unclear, covered or fading into a wrong angle, charge, shell, weapon, marker or map instead of
  no reading.
- Recognition has to work at every window size and display scaling, with HDR on and off. Flag pixel
  sizes, places or colour limits that hold for one display only and are neither derived from the
  layout nor measured on the screen.
