//! What the database users of the API and the worker may do.
//!
//! The rules are one file, `deploy/postgres_runtime_grants.sql`. An administrator can run it with
//! `psql`; [`set`] runs the same statements from inside the program, so the two cannot drift apart.

use anyhow::{Context as _, ensure};
use sqlx::{AssertSqlSafe, PgPool};

use crate::config::RuntimeRoles;

const FILE: &str = include_str!("../../../deploy/postgres_runtime_grants.sql");

/// Sets the rights of both users in one transaction. It gives the same result however often it runs.
///
/// # Errors
///
/// Returns an error, with nothing changed, when the connection does not belong to the owner of the
/// database or the users are not two plain ones besides it.
pub async fn set(pool: &PgPool, schema_owner: &str, roles: &RuntimeRoles) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let (database, owns_database) = sqlx::query_as::<_, (String, bool)>(
        "SELECT current_database()::text, pg_catalog.pg_has_role(datdba, 'USAGE')
         FROM pg_catalog.pg_database WHERE datname = current_database()",
    )
    .fetch_one(&mut *tx)
    .await?;
    // PostgreSQL only warns when somebody else than the owner takes a right away.
    ensure!(
        owns_database,
        "{schema_owner:?} must own the database {database:?} to set the rights of other users"
    );
    let Statements {
        preconditions,
        rules,
    } = statements(
        FILE,
        &[
            ("database_name", &database),
            ("schema_owner", schema_owner),
            ("api_role", &roles.api),
            ("worker_role", &roles.worker),
        ],
    )?;
    let ready = sqlx::query_scalar::<_, bool>(AssertSqlSafe(preconditions))
        .fetch_one(&mut *tx)
        .await?;
    ensure!(
        ready,
        "{:?} and {:?} must be two existing users without special rights or memberships, besides \
         the owner {schema_owner:?}",
        roles.api,
        roles.worker
    );
    sqlx::raw_sql(AssertSqlSafe(rules))
        .execute(&mut *tx)
        .await?;
    // The schema `public` holds the list of migrations, and before PostgreSQL 15 it belonged to
    // the administrator instead of the database's owner.
    let closed = sqlx::query_scalar::<_, bool>(
        "SELECT NOT pg_catalog.has_schema_privilege($1, 'public', 'USAGE')
            AND NOT pg_catalog.has_schema_privilege($2, 'public', 'USAGE')",
    )
    .bind(&roles.api)
    .bind(&roles.worker)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        closed,
        "{schema_owner:?} cannot close the schema \"public\"; it has to own it"
    );
    tx.commit().await?;
    Ok(())
}

struct Statements {
    /// One query that answers whether the rules may be applied.
    preconditions: String,
    /// Everything between the file's BEGIN and COMMIT.
    rules: String,
}

/// The SQL of the file, without the lines only `psql` understands and with its variables filled in.
fn statements(file: &str, values: &[(&str, &str)]) -> anyhow::Result<Statements> {
    let parts = || {
        let (before, transaction) = file.split_once("\nBEGIN;\n")?;
        let (_, preconditions) = before.split_once("\nSELECT ")?;
        let (preconditions, _) = preconditions.split_once("\n\\gset\n")?;
        let rules = transaction.trim_end().strip_suffix("\nCOMMIT;")?;
        Some((format!("SELECT {preconditions}"), rules))
    };
    let (preconditions, rules) =
        parts().context("deploy/postgres_runtime_grants.sql has another structure")?;
    Ok(Statements {
        preconditions: fill(&preconditions, values)?,
        rules: fill(rules, values)?,
    })
}

/// Fills in `:"name"` as an identifier and `:'name'` as a text, quoted as `psql` does it.
fn fill(sql: &str, values: &[(&str, &str)]) -> anyhow::Result<String> {
    let mut filled = String::with_capacity(sql.len());
    let mut rest = sql;
    loop {
        let next = [":\"", ":'"]
            .into_iter()
            .filter_map(|start| rest.find(start))
            .min();
        let Some(at) = next else {
            filled.push_str(rest);
            return Ok(filled);
        };
        let quote = if rest[at..].starts_with(":'") {
            '\''
        } else {
            '"'
        };
        let (name, after) = rest[at + 2..]
            .split_once(quote)
            .context("a variable without its closing quote")?;
        let (_, value) = values
            .iter()
            .find(|(known, _)| *known == name)
            .with_context(|| format!("unknown variable {name:?}"))?;
        filled.push_str(&rest[..at]);
        filled.push(quote);
        for character in value.chars() {
            if character == quote {
                filled.push(quote);
            }
            filled.push(character);
        }
        filled.push(quote);
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::{FILE, fill, statements};

    #[test]
    fn values_stay_inside_their_quotes() -> anyhow::Result<()> {
        assert_eq!(
            fill(
                r#"GRANT x TO :"role", :"role"; SELECT :'role' = a::text"#,
                &[("role", r#"a"b'c:"role""#)]
            )?,
            r#"GRANT x TO "a""b'c:""role""", "a""b'c:""role"""; SELECT 'a"b''c:"role"' = a::text"#
        );
        assert!(fill("SELECT :'other'", &[("role", "a")]).is_err());
        assert!(fill("SELECT :'role", &[("role", "a")]).is_err());
        Ok(())
    }

    #[test]
    fn the_file_becomes_plain_sql() -> anyhow::Result<()> {
        let values = [
            ("database_name", "commit"),
            ("schema_owner", "commit"),
            ("api_role", "commit_api"),
            ("worker_role", "commit_worker"),
        ];
        let sql = statements(FILE, &values)?;
        assert!(
            sql.preconditions
                .starts_with("SELECT current_database() = 'commit'")
        );
        assert!(
            sql.rules
                .contains(r#"REVOKE CONNECT, TEMPORARY ON DATABASE "commit" FROM PUBLIC;"#)
        );
        assert!(sql.rules.trim_end().ends_with(r#"TO "commit_api";"#));
        for part in [&sql.preconditions, &sql.rules] {
            assert!(!part.contains('\\'), "{part}");
        }
        assert!(statements("SELECT 1;", &values).is_err());
        Ok(())
    }
}
