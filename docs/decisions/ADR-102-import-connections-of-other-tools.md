# ADR-102: Connections of other tools are imported without their passwords, and never less safe

- **Status:** Accepted (v0.10).

## Context

People who come from DBeaver, DataGrip or Beekeeper Studio have their connections there. Typing them again is slow, and a mistake can reach the wrong server. The three tools keep addresses in files that can be read (JSON, XML and SQLite), and passwords apart from them or encrypted.

## Decision

1. **No password is read.** DBeaver's `credentials-config.json` and Beekeeper Studio's `.key` are refused by name, before they are opened, also when the user picks them. Beekeeper Studio's encrypted columns are not in the query. A password inside a URL is dropped while the URL is parsed. SaveSlot asks on the first connect.
2. **Messages cannot quote a file.** What was left out, and why a connection is refused, are enums in `saveslot-core::foreign`. Their texts are made in the UI. A parameter SaveSlot does not take over is named without its value. A URL whose password cuts it short (a `/`, `?` or `#` that was not escaped) is refused, because pieces of the password would show up as its port, database or parameters. A host is taken only when it has the form of a name, an address or a socket, in every tool, because `u:secret@h` or `address=(…)(password=…)` can stand in that field too. A parameter that comes after a password in a URL is not named.
3. **DBeaver's user names are typed.** DBeaver encrypts them together with the passwords, with a key that is the same for everybody. Reading one means decrypting the other. The preview has one field for all of them. Older and shared projects have the user in the readable file, and that one is used.
4. **A connection with an SSH tunnel is not ticked.** SaveSlot has no tunnels. Without one, `localhost` is the user's own computer, which may have a database of the same name. Ticked anyway, it is imported, and the report says so. The same goes for any tunnel or handler SaveSlot does not know, for driver parameters that lead elsewhere (`socketFactory`, `socksProxyHost`, `service` and others), and for a data source of DataGrip without its entry in `dataSources.local.xml`, where the tunnel would be. DBeaver adds the handlers of a network profile to those of the connection, and so does SaveSlot.
5. **TLS is never weaker than it was.** Off becomes `prefer`. The parameters of a URL and the driver properties beside it are judged together, as the driver does. When they and the tool's settings differ, the stricter one counts. An unknown mode refuses the connection. MySQL and MariaDB cannot check the authority without the host name, so `verify-ca` becomes `verify-full`.
6. **One target, one connection,** as everywhere in the list. Two connections are compared only when both have a user: `app` and `admin` on one database are two.
7. **All or nothing.** The list is judged again when the user confirms, and is then written once. If that fails, nothing is imported and the list is as before.
8. **The other tool's files are only read.** `app.db` is opened read-only, and as immutable when it has no write-ahead log, so that SQLite makes no files beside it.

## Rejected

- **Decrypting DBeaver's file for the user names.** The passwords would be in memory, and SaveSlot would hold the key of another program.
- **Importing connections with a tunnel like the others.** See 4.
- **Importing drivers that speak PostgreSQL's protocol, such as Redshift.** SaveSlot does not support those servers.
- **A default port for a port that cannot be read.** It could reach another server.

## Consequences

- The formats belong to the other tools and can change. What is not recognised is listed as not imported, with its reason.
- DataGrip's format was taken from published files and descriptions. It was not checked against an export of the current version.
