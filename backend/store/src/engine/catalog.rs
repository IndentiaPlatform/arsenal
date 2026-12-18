use super::*;
use regex::Regex;
pub(super) struct Key {
    pub name: String,
    pub columns: Vec<Expr>,
    pub filter: Option<Expr>,
    pub primary: bool,
}
pub(super) struct Table {
    pub fields: Names,
    pub required: Vec<usize>,
    pub defaults: Vec<(usize, Expr)>,
    pub keys: Vec<Key>,
    pub checks: Vec<(String, Expr)>,
    pub refs: Vec<ForeignKeyConstraint>,
    pub serial: Option<usize>,
}
pub(super) struct Rule {
    pub name: String,
    pub table: String,
    pub timing: String,
    pub event: String,
    pub columns: Vec<String>,
    pub when: Option<Expr>,
    pub body: Vec<Statement>,
}
pub(super) struct Catalog {
    pub tables: BTreeMap<String, Table>,
    pub views: HashMap<String, Box<Query>>,
    pub rules: Vec<Arc<Rule>>,
    pub seed: Vec<Statement>,
    pub metadata: Relation,
}
pub(super) static CAT: LazyLock<Catalog> =
    LazyLock::new(|| build().expect("invalid Arsenal registry schema"));
fn columns(v: Vec<IndexColumn>) -> Vec<Expr> {
    v.into_iter().map(|c| c.column.expr).collect()
}
pub(super) fn rule(sql: &str) -> Result<Arc<Rule>> {
    static RULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)^CREATE\s+(?:TEMP\s+)?TRIGGER\s+(\w+)\s+(BEFORE|AFTER|INSTEAD OF)\s+(INSERT|UPDATE|DELETE)(?:\s+OF\s+([\w,\s]+?))?\s+ON\s+(\w+)\s+(?:FOR EACH ROW\s+)?(?:WHEN\s+(.*?)\s+)?BEGIN\s+(.*;)\s*END\s*;?$").unwrap()
    });
    let cap = RULE.captures(sql.trim()).ok_or_else(|| {
        invalid(format!(
            "invalid registry rule {}",
            sql.lines().next().unwrap_or("")
        ))
    })?;
    let when = cap
        .get(6)
        .map(|s| {
            Parser::new(&GenericDialect)
                .try_with_sql(s.as_str())?
                .parse_expr()
        })
        .transpose()
        .map_err(invalid)?;
    Ok(Arc::new(Rule {
        name: name(&cap[1]),
        table: name(&cap[5]),
        timing: cap[2].to_uppercase(),
        event: cap[3].to_uppercase(),
        columns: cap
            .get(4)
            .map(|x| x.as_str().split(',').map(|s| name(s.trim())).collect())
            .unwrap_or_default(),
        when,
        body: parse(&cap[7]).map_err(|e| invalid(format!("rule {}: {e}", &cap[1])))?,
    }))
}
fn build() -> Result<Catalog> {
    let mut tables = BTreeMap::new();
    let mut views = HashMap::new();
    let mut rules = vec![];
    let mut metadata = Relation {
        names: Arc::new(
            ["type", "name", "tbl_name", "sql"]
                .map(String::from)
                .to_vec(),
        ),
        ..Default::default()
    };
    let mut definitions = String::from(include_str!("../schema.sql"));
    for src in [include_str!("../rules.sql"), include_str!("../rpm.sql")] {
        let cleaned = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        for fragment in cleaned.split("CREATE ").skip(1) {
            let sql = format!("CREATE {}", fragment.trim());
            if sql.starts_with("CREATE TRIGGER") {
                rules.push(rule(&sql)?);
            } else {
                definitions.push('\n');
                definitions.push_str(&sql);
            }
        }
    }
    for stmt in parse(&definitions)? {
        let sql = stmt.to_string().encode();
        match stmt {
            Statement::CreateTable(t) => {
                let table = name(&t.name);
                let mut fields = Vec::new();
                let mut required = vec![];
                let mut defaults = vec![];
                let mut keys = vec![];
                let mut refs = vec![];
                let mut checks = vec![];
                for (i, col) in t.columns.into_iter().enumerate() {
                    fields.push(col.name.value.clone());
                    for opt in col.options {
                        match opt.option {
                            ColumnOption::PrimaryKey(_) => keys.push(Key {
                                name: format!("{table}_pkey"),
                                columns: vec![Expr::Identifier(col.name.clone())],
                                filter: None,
                                primary: true,
                            }),
                            ColumnOption::NotNull => required.push(i),
                            ColumnOption::Default(e) => defaults.push((i, e)),
                            ColumnOption::Check(c) => {
                                checks.push((col.name.value.clone(), *c.expr))
                            }
                            _ => return Err(invalid(format!("column {}: {opt}", col.name))),
                        }
                    }
                }
                for constraint in t.constraints {
                    match constraint {
                        TableConstraint::Check(c) => {
                            checks.push((c.name.map(name).unwrap_or_default(), *c.expr))
                        }
                        TableConstraint::PrimaryKey(k) => keys.push(Key {
                            name: k.name.map(name).unwrap_or_else(|| format!("{table}_pkey")),
                            columns: columns(k.columns),
                            filter: None,
                            primary: true,
                        }),
                        TableConstraint::Unique(k) => keys.push(Key {
                            name: k.name.map(name).unwrap_or_default(),
                            columns: columns(k.columns),
                            filter: None,
                            primary: false,
                        }),
                        TableConstraint::ForeignKey(f) => refs.push(f),
                        _ => return Err(invalid("unexpected registry constraint")),
                    }
                }
                let serial = keys
                    .iter()
                    .filter(|k| k.primary && k.columns.len() == 1)
                    .find_map(|k| {
                        let field = name(&k.columns[0]);
                        let ty = crate::archive::SCHEMA.get(&table)?.get(&field)?;
                        if !ty.starts_with("int") {
                            return None;
                        }
                        fields.iter().position(|f| *f == field)
                    });
                metadata.rows.push(Arc::new(vec![
                    "table".encode(),
                    table.encode(),
                    table.encode(),
                    sql,
                ]));
                tables.insert(
                    table,
                    Table {
                        fields: Arc::new(fields),
                        required,
                        defaults,
                        checks,
                        keys,
                        serial,
                        refs,
                    },
                );
            }
            Statement::CreateIndex(i) => {
                let table = name(i.table_name);
                let key = i.name.map(name).unwrap_or_default();
                metadata.rows.push(Arc::new(vec![
                    "index".encode(),
                    key.encode(),
                    table.encode(),
                    sql,
                ]));
                if i.unique {
                    tables
                        .get_mut(&table)
                        .ok_or_else(|| invalid("missing index table"))?
                        .keys
                        .push(Key {
                            name: key,
                            columns: columns(i.columns),
                            filter: i.predicate,
                            primary: false,
                        });
                }
            }
            Statement::CreateView(v) => {
                views.insert(name(v.name), v.query);
            }
            _ => return Err(invalid("unexpected registry definition")),
        }
    }
    if tables
        .keys()
        .map(String::as_str)
        .ne(crate::archive::tables())
    {
        return Err(invalid("archive schema mismatch"));
    }
    Ok(Catalog {
        tables,
        views,
        rules,
        metadata,
        seed: parse(include_str!("../seed.sql"))?,
    })
}
