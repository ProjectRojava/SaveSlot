-- $1 = schema name, $2 = table name
select t.estimated_row_count::text as estimated_rows
from [show tables] t
where t.schema_name = $1 and t.table_name = $2
