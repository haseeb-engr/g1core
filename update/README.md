# Updates of g1core

Robots look for a new release after the start and every hour. The g1core page
then says so, and a paired person presses **Update**. Robots may be in different
networks; each needs only the internet, or somebody with the release file.
Only g1core is updated, never Unitree's firmware.

## Release a version

1. Raise `version` in `Cargo.toml`, run all tests, build for the robot, try it on one robot.
2. `update/release.py make "What is new"` signs the build.
3. Upload the files from `~/.config/g1fleet/release` to the release page.

## Set up a robot (once)

1. Copy `g1core_update.py` and `~/.config/g1fleet/release-signers` to `~/g1core`,
   and the three `g1core-update*` units to `~/.config/systemd/user`.
2. In `g1core.toml`: `also_paired = true` under `[network]`, and `[update]` with
   `dir = "/home/unitree/g1core"`.
3. `~/g1core/update.ini`:

       [update]
       url = https://github.com/haseeb-engr/g1core/releases/latest/download
       automatic = no

   With `automatic = yes` the robot installs new versions without asking.
4. `systemctl --user enable --now g1core-update-check.timer`

Codes for people: `g1core --config g1core.toml pair "Anna"` on the robot.

## What protects the robot

- A release is installed only if it is signed with the release key and newer.
  The address needs no trust. No data about the robot is sent to it.
- The new version must run and, if there was live data before, still have it.
  Otherwise the previous version comes back. The same happens after a power cut.
- The open page (8701) only shows the message. The button works on the encrypted
  page (8743) for paired computers, and on the robot itself.
- Settings, voices and recordings are never replaced.

**Whoever has `~/.config/g1fleet/release_key` can install programs on every robot.**
Keep it off GitHub and keep one offline copy: without it no robot accepts another update.

Before a program that can move the robot is delivered this way, updates must be
refused while the robot is in use.
