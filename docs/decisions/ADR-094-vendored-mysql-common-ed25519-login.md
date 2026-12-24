# ADR-094: A vendored mysql_common with the ed25519 login fix

- **Status:** Accepted.

## Context
A MariaDB account that uses the `ed25519` plugin was refused now and then with "Access denied" although the password was right. CI showed it as a test that failed once in a while (`ed25519_connects_to_mariadb`).

MariaDB sends 32 random bytes and the client signs them. `AuthSwitchRequest::plugin_data` in `mysql_common` 0.37.3 drops a zero at the end of the data for every plugin, because MySQL's older plugins end their 20 bytes with one. When the last random byte is zero, 31 bytes are signed and the server refuses the signature. That is one login in 256: of 4,000 logins against MariaDB 11.8, the 17 whose challenge ended in zero were refused and the other 3,983 were accepted.

`mysql_common` 0.38.2 drops the zero only for the plugins that add one. The latest released `mysql_async`, 0.37.1, needs `mysql_common` 0.37, so an update cannot bring the fix in.

## Decision
Vendor `mysql_common` 0.37.3 under `vendor/mysql_common` and use it through `[patch.crates-io]`, as ADR-013 does for `gpui-component`. The only change is `AuthSwitchRequest::plugin_data`, marked with a `SaveSlot patch (ADR-094)` comment; it does what 0.38.2 does.

Rejected:
- **`mysql_async` from its Git repository**, which already uses 0.38.2: it brings in unreleased changes to the whole driver.
- **Trying again after "Access denied"**: SaveSlot cannot tell this case from a wrong password, and every wrong password would count twice towards an account lock.

## Consequences
- `an_ed25519_challenge_keeps_a_zero_at_its_end` in `saveslot-mysql` fails if the patch is lost. It is the reason `mysql_common` is a development dependency there.
- `vendor/` is outside the workspace, so clippy and the workspace tests do not run on the copy.
- `mysql_async` stays pinned (ADR-082). Security fixes for `mysql_common` 0.37 have to be applied to the copy by hand.

## Revisit when
A released `mysql_async` uses `mysql_common` 0.38.2 or later. Then delete `vendor/mysql_common` and its `[patch]` line, and keep the test.
