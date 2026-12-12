# Generate test data

Fill a table with realistic rows: names, emails, addresses, numbers, dates and more. The rows fit the table's column types, primary and unique keys, and foreign keys. Use it to try a schema, a query or a screen with data that looks like the real thing.

## Where

**Schema tree → right-click a table → Generate test data…**

## Choosing how each column is filled

The dialog lists the table's columns. For each one, SaveSlot suggests a generator from the column's type and name. For example, `email` gets emails, `city` gets cities, a `date` column gets dates and a foreign key gets existing keys. You can change any of them:

| Generator | Parameters | Example |
|---|---|---|
| Default value | | Leaves the column out, so the database fills it (serial, identity, defaults, generated columns). |
| NULL | | Every row gets NULL. |
| Sequence | start, step | `1000, 10` gives 1000, 1010, 1020, …. Leave the start empty to continue after the column's current maximum. |
| Random integer | min..max | `18..90` |
| Random decimal | min..max, decimals | `0..500, 2` |
| From a list | values, comma-separated | `open, closed, pending` |
| Pattern | `#` a digit, `?` a capital letter, `*` a letter or digit, `\` before a character keeps it as is | `???-####` gives `KQZ-4821` |
| Date / Date and time | YYYY-MM-DD..YYYY-MM-DD | `2024-01-01..2024-12-31` |
| Existing referenced key | | Picks a key that already exists in the referenced table. |
| First name, Last name, Full name, User name, Email, Phone number, Street address, City, Country, Postal code, Company, URL, Words, Sentence, UUID, True or false, Time of day, Interval, JSON object, Bytes, IP address, Network (CIDR) | | Built-in values. |

- **NULL %:** the share of rows that get NULL instead, from 0 to 100.
- **Unique:** every value of the run is different. Columns of a single-column primary or unique key start ticked. Text gets a short suffix (`.k3x9142@example.com`) so values cannot repeat. Other generators try again when a value repeats. If they run out, for example 500 unique rows from a list of five values, generation stops and says which key ran out.

Keys made of several columns (such as an order item's order and product) never repeat either.

Text is cut to fit the column (`varchar(40)`). Numbers fit `numeric(p, s)`.

Warnings under the columns point out what will fail, such as a NOT NULL column set to NULL.

## Preview

**Preview** shows the first 20 rows exactly as they will be written. The rows are random but fixed for the dialog: generating writes the same first rows.

## Foreign keys

A foreign key takes up to 10,000 existing keys from the referenced table and picks among them. If the referenced table is empty, generation stops and asks you to fill it first, unless the column allows NULL.

Tick **Also fill the tables it references** to fill them first, with the number of rows you give for each. SaveSlot follows the foreign keys through every level (order items → orders → customers) and fills the tables in order, each with its suggested generators. Before they exist, the preview shows `…1`, `…2` for their keys. Tables that reference each other in a cycle cannot be filled this way: the run stops and names them.

## Running

**Generate** runs in the background with its progress in **Background tasks**. It uses the same fast load as imports (`COPY` on PostgreSQL). Each table is loaded in one transaction: if a row is refused, for example by a `CHECK` constraint SaveSlot does not understand, or a unique value that already exists in the table, that table is rolled back and the task says which row failed. Tables filled before it stay filled. **Stop** in Background tasks cancels it in the same way.

Read-only connections refuse to generate data, and production connections ask for a confirmation first.

## Limits

- `CHECK` constraints are not read. Choose ranges and lists that satisfy them.
- Arrays, ranges, geometry and other special types are left to their default or NULL.
- Unique values are unique within a run. Random values can still match rows that were already in the table, and then that row is refused. Sequences avoid this by continuing after the current maximum.
- At most 10,000,000 rows per table and run.
