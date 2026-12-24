# ADR-091: The macOS app bundle is ad-hoc signed

## Context

Releases are not signed with a Developer ID. 0.8.0 shipped `SaveSlot.app` with only the signature the linker puts on the executable. That signature expects sealed resources the bundle does not have, so `codesign --verify` fails and macOS tells the user a downloaded app is "damaged".

## Decision

`scripts/package.sh` signs the whole bundle ad hoc (`codesign --force --sign -`) and then verifies it, so a broken bundle fails the release build.

## Consequences

The app is still not notarised: the first start is blocked until the user chooses **Open Anyway** or removes the quarantine flag. A Developer ID signature and notarisation would remove that step and need a paid Apple account.
