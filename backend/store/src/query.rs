use crate::{Cell, Decode, Encode, FromRow, Graph, Record, Result, Row};
use futures::{Stream, TryStreamExt};
use std::marker::PhantomData;
pub struct AssertSqlSafe<T>(pub T);
impl<T: AsRef<str>> AsRef<str> for AssertSqlSafe<T> {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}
#[derive(Debug)]
pub struct QueryResult(pub(crate) u64);
impl QueryResult {
    pub fn rows_affected(&self) -> u64 {
        self.0
    }
}
pub struct Arguments;
pub struct Response {
    pub(crate) rows: Vec<Record>,
    pub(crate) changes: u64,
}
pub trait Executor<'e>: Sized + Send + 'e {
    type Database;
    fn run<'q>(
        self,
        sql: String,
        params: Vec<Cell>,
    ) -> futures::future::BoxFuture<'q, Result<Response>>
    where
        'e: 'q;
    fn execute(
        self,
        sql: impl AsRef<str>,
    ) -> impl std::future::Future<Output = Result<QueryResult>> + Send + 'e {
        let res = self.run(sql.as_ref().to_owned(), Vec::new());
        async move { Ok(QueryResult(res.await?.changes)) }
    }
}
pub trait GraphExecutor<'e>: Executor<'e, Database = Graph> {}
impl<'e, T: Executor<'e, Database = Graph>> GraphExecutor<'e> for T {}
pub struct Query<'a, D, O, A = Arguments> {
    sql: String,
    params: Vec<Cell>,
    map: fn(&Record) -> Result<O>,
    _type: PhantomData<(&'a (), D, A)>,
}
pub type QueryAs<'a, D, O, A> = Query<'a, D, O, A>;
pub type QueryScalar<'a, D, O, A> = Query<'a, D, O, A>;
fn make<D, O>(sql: &str, map: fn(&Record) -> Result<O>) -> Query<'static, D, O> {
    Query {
        sql: sql.to_owned(),
        params: vec![],
        map,
        _type: PhantomData,
    }
}
pub fn query(sql: impl AsRef<str>) -> Query<'static, Graph, Record> {
    make(sql.as_ref(), |row| Ok(row.clone()))
}
pub use query as raw_sql;
pub fn project<O>(sql: &str, map: fn(&Record) -> Result<O>) -> Query<'static, Graph, O> {
    make(sql, map)
}
pub fn query_as<D, O: for<'r> FromRow<'r, Record>>(sql: impl AsRef<str>) -> Query<'static, D, O> {
    make(sql.as_ref(), |row| O::from_row(row))
}
pub fn query_scalar<D, O: Decode>(sql: impl AsRef<str>) -> Query<'static, D, O> {
    make(sql.as_ref(), |r| r.try_get(0))
}
impl<D, O, A> Query<'_, D, O, A> {
    pub fn bind(mut self, value: impl Encode) -> Self {
        self.params.push(value.encode());
        self
    }
    pub async fn execute<'e>(
        self,
        executor: impl Executor<'e, Database = D>,
    ) -> Result<QueryResult> {
        Ok(QueryResult(
            executor.run(self.sql, self.params).await?.changes,
        ))
    }
    pub async fn fetch_one<'e>(self, e: impl Executor<'e, Database = D>) -> Result<O> {
        self.fetch_optional(e)
            .await?
            .ok_or(crate::Error::RowNotFound)
    }
    pub async fn fetch_optional<'e>(self, e: impl Executor<'e, Database = D>) -> Result<Option<O>> {
        e.run(self.sql, self.params)
            .await?
            .rows
            .first()
            .map(self.map)
            .transpose()
    }
    pub async fn fetch_all<'e>(self, e: impl Executor<'e, Database = D>) -> Result<Vec<O>> {
        self.fetch_iter(e).await?.collect()
    }
    /// Release the executor before decoding the materialized rows in batches.
    pub async fn fetch_iter<'e>(
        self,
        e: impl Executor<'e, Database = D>,
    ) -> Result<impl ExactSizeIterator<Item = Result<O>>> {
        let rows = e.run(self.sql, self.params).await?.rows;
        let map = self.map;
        Ok(rows.into_iter().map(move |row| map(&row)))
    }
    pub fn fetch<'e>(
        self,
        e: impl Executor<'e, Database = D>,
    ) -> impl Stream<Item = Result<O>> + Unpin + 'e
    where
        O: 'e,
    {
        let r = e.run(self.sql, self.params);
        let map = self.map;
        Box::pin(
            futures::stream::once(r)
                .map_ok(move |r| futures::stream::iter(r.rows.into_iter().map(move |v| map(&v))))
                .try_flatten(),
        )
    }
}
pub struct QueryBuilder<D = Graph> {
    sql: String,
    params: Vec<Cell>,
    marker: PhantomData<D>,
}
pub struct Separated<'a> {
    builder: &'a mut QueryBuilder,
    first: bool,
}
impl Separated<'_> {
    pub fn push_bind(&mut self, v: impl Encode) -> &mut Self {
        if !self.first {
            self.builder.push(", ");
        }
        self.first = false;
        self.builder.push_bind(v);
        self
    }
}
impl QueryBuilder<Graph> {
    pub fn sql(&self) -> &str {
        &self.sql
    }
    pub fn new(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            params: vec![],
            marker: PhantomData,
        }
    }
    pub fn push(&mut self, s: impl std::fmt::Display) -> &mut Self {
        self.sql.push_str(&s.to_string());
        self
    }
    pub fn push_bind(&mut self, v: impl Encode) -> &mut Self {
        self.params.push(v.encode());
        self.push(format!("${}", self.params.len()))
    }
    pub fn push_values<I: IntoIterator>(
        &mut self,
        values: I,
        mut f: impl FnMut(Separated<'_>, I::Item),
    ) -> &mut Self {
        self.push(" VALUES ");
        for (i, v) in values.into_iter().enumerate() {
            if i > 0 {
                self.push(",");
            }
            self.push("(");
            f(
                Separated {
                    builder: self,
                    first: true,
                },
                v,
            );
            self.push(")");
        }
        self
    }
    pub fn build(&self) -> Query<'static, Graph, Record> {
        let mut q = query(&self.sql);
        q.params = self.params.clone();
        q
    }
    pub fn build_query_as<O: for<'r> FromRow<'r, Record>>(&self) -> Query<'static, Graph, O> {
        let mut q = query_as(&self.sql);
        q.params = self.params.clone();
        q
    }
    pub fn build_query_scalar<O: Decode>(&self) -> Query<'static, Graph, O> {
        let mut q = query_scalar(&self.sql);
        q.params = self.params.clone();
        q
    }
}
