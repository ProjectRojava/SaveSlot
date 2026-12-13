# ADR-062: Routines, triggers, rules, policies and privileges

- **Status:** Accepted (Phase 14i).

## Context

These kinds are defined by source text, and privileges belong to every kind. CockroachDB v26.4 has functions, procedures, triggers and row-level security policies; it has no rules and no column privileges, records no dependencies on functions, and refuses `DROP FUNCTION … CASCADE`. It writes a trigger's `WHEN` without the parentheses its own parser asks for.

## Decision

1. **The server's definition is compared and written.** Routines (`pg_get_functiondef`), triggers (`pg_get_triggerdef`), rules (`pg_get_ruledef`) and policies (put together from `pg_policy`) are compared after removing the own schema's qualifiers, and written as they are, without the formatter. Between PostgreSQL and CockroachDB, routines are compared by body and language only.
2. **In place only where the server allows it.** A routine whose body changed is `CREATE OR REPLACE`d. A change of arguments or result drops and creates it. Triggers, rules and policies are always dropped and created.
3. **Dependents are found by name.** A trigger or policy whose text names a recreated routine, a view that does, and whatever sits on a view that is recreated or a table whose column changes type, is dropped and created with it. Other dependents (a column default, a check, an index expression) make the server refuse the drop; nothing is cascaded.
4. **Privileges are one list on every object** (`ObjectMeta::grants`, `SchemaModel::grants`; a column privilege names its column). The owner's own are left out. A routine or type without an access list gets the built-in `PUBLIC` privilege read in its place, so that taking it away is a change. On CockroachDB `admin` and `root` are left out.
5. **The model is version 4.** Overloads are keyed by argument types; CockroachDB's short names are read as PostgreSQL's.
6. **Owners and privileges are written only when asked** (`DdlOptions::owners`, `grants`). The table dialog asks, so a view it has to recreate keeps both.

## Consequences

- A name that appears in a text for another reason recreates an object that did not need it. That is harmless; missing one would stop the change.
- Name matching misses a call written only through `search_path` tricks or built at run time. The server then refuses, or the routine fails when run.
- Aggregates are not compared. Row-level security policies that read other tables are not ordered against changes to those tables.
- On CockroachDB, replacing a routine that something depends on fails with the server's message.
