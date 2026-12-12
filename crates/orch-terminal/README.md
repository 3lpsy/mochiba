# mochiba-orch-terminal

`Terminal` opens an interactive `/bin/sh -i` on a new PTY in the session workspace. `mochiba-orch-core`
uses it for terminal requests.

- The shell gets a cleared environment (`HOME` as the session home, a fixed `PATH`, `TERM`,
  `LANG`, `SHELL`), its own session and controlling terminal, and drops to the requested Unix
  identity when the daemon is root. Without root, the requested identity must equal the
  daemon's own.
- Sizes run from 1 to 500 columns and rows. One `input` call takes 1 to 4,096 bytes.
- `close` kills the process group and waits at most five seconds. Drop also kills it.
- Unix only.
