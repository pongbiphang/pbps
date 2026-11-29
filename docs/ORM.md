# Using pbps with an ORM

An application that uses pbps for its schema usually still uses an ORM or a
query builder for its queries. The two do different jobs:

- **pbps owns the schema.** The declarations under `schema/` are the source of
  truth. `pbps bootstrap` creates the schema in an empty database once. After
  that, `pbps plan` and `pbps apply --plan` are the only way the schema
  changes, and every change is reviewed in git.
- **The ORM owns the queries and the types.** It reads the database that pbps
  applied, and generates its models or types from what it reads.

This page is for SQLite. The examples were run as written with pbps built from
this repository, Node.js 24.22.0, drizzle-kit 0.31.11 with drizzle-orm 0.45.4
and better-sqlite3 13.2.0, and Prisma 7.10.1. Other versions and other tools
are not checked here.

## The loop

1. Change a declaration under `db/schema/`.
2. `pbps --project db plan --env local --out plan.json`, and review the plan.
3. `pbps --project db apply --env local --plan plan.json --checksum <the checksum plan printed>`.
   When the plan says it needs approval (`needs approval to apply: --allow constraint`),
   add that `--allow` to the command.
4. Re-read the database with the ORM (`drizzle-kit pull` or `prisma db pull`),
   then regenerate its types.

**Never run the ORM's own schema commands against a pbps database**:
`drizzle-kit push`, `drizzle-kit migrate`, `prisma db push`,
`prisma migrate dev` or `prisma migrate deploy`. They change the schema outside
pbps's plans: nobody reviewed the change, and pbps's record no longer describes
the database. Prisma's can also drop pbps's ledger (below).

## The ledger is not the application's

pbps records what it applied in three tables in the database itself:
`__pbps_state`, `__pbps_lock` and `__pbps_environment`. An ORM that reads the
database sees them as three more tables. Leave them out of the ORM's models,
in the way each tool allows:

| Tool | Setting | What it does |
|---|---|---|
| drizzle-kit | `tablesFilter: ["!__pbps_state", "!__pbps_lock", "!__pbps_environment"]` | `drizzle-kit pull` does not write the three tables. |
| Prisma 7 | `@@ignore` on the three models `prisma db pull` writes | The generated client has no model for them, a later `prisma db pull` keeps the `@@ignore`, and Prisma's diff from the database to the schema is empty. |

Do not delete the three models from `schema.prisma` instead. Prisma then reads
them as tables to remove: `prisma migrate diff --from-config-datasource
--to-schema prisma/schema.prisma --script` prints a `DROP TABLE` for each
ledger table, and `prisma db push` stops only to warn that it is about to drop
the ledger tables that hold rows, asking for `--accept-data-loss`.

Both settings name the three tables exactly. A pattern such as `__pbps_*` would
also hide an application table whose name starts that way: pbps accepts a table
called `__pbps_custom`, and it is the application's. With the exact names it
stays in the ORM's models, and so does `pbps_settings` in the example below.

## Example

The application keeps its pbps project in `db/` and its database in `app.db`.

```sh
pbps --project db init --dialect sqlite --env local
```

`db/schema/main.users.yml`:

```yaml
table: main.users
columns:
  id:
    type: integer
    nullable: false
  email:
    type: text
    nullable: false
  created_at:
    type: datetime
    nullable: false
    default: CURRENT_TIMESTAMP
primary_key: [id]
indexes:
  ux_users_email:
    columns: [email]
    unique: true
```

`db/schema/main.posts.yml`:

```yaml
table: main.posts
columns:
  id:
    type: integer
    nullable: false
  user_id:
    type: integer
    nullable: false
  title:
    type: text
    nullable: false
primary_key: [id]
foreign_keys:
  fk_posts_user:
    columns: [user_id]
    references: main.users(id)
    on_delete: cascade
```

`db/schema/main.pbps_settings.yml`, an application table whose name contains
`pbps`:

```yaml
table: main.pbps_settings
columns:
  key:
    type: text
    nullable: false
  value:
    type: text
    nullable: true
primary_key: [key]
```

Create the database, then plan and apply against it from now on:

```sh
pbps --project db plan
pbps --project db bootstrap --db ./app.db --create
export LOCAL_CONN=./app.db
```

### drizzle-kit

`drizzle.config.ts`:

```ts
import { defineConfig } from "drizzle-kit";

export default defineConfig({
  dialect: "sqlite",
  dbCredentials: { url: "./app.db" },
  // pbps's ledger: three tables that are not the application's.
  tablesFilter: ["!__pbps_state", "!__pbps_lock", "!__pbps_environment"],
  out: "./drizzle",
});
```

```sh
npm install drizzle-kit@0.31.11 drizzle-orm@0.45.4 better-sqlite3@13.2.0
npx drizzle-kit pull
```

`drizzle/schema.ts` then holds `users`, `posts` and `pbpsSettings`, and no
ledger table.

### Prisma 7

`prisma.config.ts`:

```ts
import { defineConfig } from "prisma/config";

export default defineConfig({
  schema: "prisma/schema.prisma",
  datasource: { url: "file:./app.db" },
});
```

`prisma/schema.prisma` before the first pull:

```prisma
generator client {
  provider = "prisma-client"
  output   = "../generated/prisma"
}

datasource db {
  provider = "sqlite"
}
```

```sh
npm install prisma@7.10.1 @prisma/client@7.10.1
npx prisma db pull
```

The pull writes six models. Three of them are the ledger, mapped to their
tables: `pbps_environment`, `pbps_lock` and `pbps_state`. Add `@@ignore` under
each one's `@@map`, and keep the columns the pull wrote:

```prisma
model pbps_environment {
  // the columns prisma db pull wrote
  @@map("__pbps_environment")
  @@ignore
}

model pbps_lock {
  // the columns prisma db pull wrote
  @@map("__pbps_lock")
  @@ignore
}

model pbps_state {
  // the columns prisma db pull wrote
  @@map("__pbps_state")
  @@ignore
}
```

Then generate the client:

```sh
npx prisma generate
```

`generated/prisma/models` then holds `users`, `posts` and `pbps_settings`.

## What each tool reads differently

These are the other tools' readings of what pbps applied. They were measured
with the versions above.

- **drizzle-kit and a view body on more than one line.** `drizzle-kit pull`
  stops with `Could not process view`. A body written on one line reads. Write
  it on one line before the view is first created: for a view that already
  exists, changing only the body's layout is no change to pbps (`plan` says
  `No changes.`), so the stored body stays as it was.
- **drizzle-kit and `type: boolean`.** It reads the column as `numeric()` and
  leaves out its default.
- **Prisma and a `text` column with `default: CURRENT_TIMESTAMP`.** It reads
  the default as the literal text, `@default("CURRENT_TIMESTAMP")`. Declared
  as `type: datetime`, as in the example, the column reads as
  `DateTime @default(now())`.

## If the ledger is dropped anyway

pbps cannot recover the ledger's history from the database. Nor can it tell
from the database alone whether pbps ever managed it, since nothing outside the
file remembers. So once the three tables are gone:

- `status`, `doctor`, `plan --env` and `verify --env` say that the database has
  no pbps ledger but holds declared objects, and name them. They say that
  either pbps never managed it or its ledger was removed.
- An `apply` of a plan saved before the drop refuses before it changes
  anything. It says the ledger's tables were removed after the plan was made,
  or this is not the database the plan was made against.

To keep the history, restore the database from a backup. Otherwise check that
the schema still matches the declarations, then record it again:

```sh
pbps --project db diff --env local
pbps --project db baseline --env local --reason "ledger dropped by the ORM"
```

`baseline` starts the history again at entry #1. Plans saved before the drop
have to be made again.
