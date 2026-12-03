-- $1 = schema, $2 = table. CockroachDB partitions are zone-config based, not child tables.
select null::text, null::text where $1::text is null and $2::text is null
