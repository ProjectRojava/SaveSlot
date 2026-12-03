select database_name::text as name, owner::text as owner, null::text as comment
from [show databases]
order by database_name
