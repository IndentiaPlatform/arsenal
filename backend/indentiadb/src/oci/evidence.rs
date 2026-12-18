use super::*;
// Published inventory is administrative data. Match by immutable digest,
// never by a mutable tag or by repository name.
pub(crate) async fn evidence(
    State(db): State<Db>,
    Extension(u): Extension<Identity>,
    Query(q): Query<Ref>,
) -> Result<Json<Value>> {
    u.require_admin()?;
    image::hash(&q.digest)?;
    let ns = Namespace::load(&db, &q.org).await?;
    require(
        ns.org
            .access(&u, &q.repo, false)?
            .images
            .contains_key(&q.digest),
        MISSING,
    )?;
    let key = literal(&q.digest);
    let matches = db
        .select(&format!(
            "SELECT DISTINCT ?revision ?captured ?status WHERE {{
      GRAPH <{}snapshots> {{ ?g a:revision ?revision }}
      GRAPH ?g {{ ?image a:digest {key} ; a:status ?status . ?snap a:capturedAt ?captured }}
    }} ORDER BY DESC(?captured) LIMIT 1",
            db.ns
        ))
        .await?;
    let Some(record) = matches.first() else {
        return Ok(Json(Value::Null));
    };
    let rev = record
        .get("revision")
        .filter(|s| crate::db::digest(s))
        .ok_or(Code::SERVICE_UNAVAILABLE)?;
    let graph = format!("<{}graph/{rev}>", db.ns);
    let components = db
        .select(&format!(
            "SELECT DISTINCT ?package ?supplier ?issue ?license WHERE {{
      GRAPH {graph} {{ ?image a:digest {key} ; a:dependsOn+ ?part .
       ?part a:package ?package ; a:supplier ?supplier .
       OPTIONAL {{ ?part a:affectedBy ?issue }} OPTIONAL {{ ?part a:license ?license }} }}
    }} LIMIT 501"
        ))
        .await?;
    let findings=db.select(&format!("SELECT DISTINCT ?issue WHERE {{ GRAPH {graph} {{ ?image a:digest {key} ; a:affectedBy ?issue }} }} LIMIT 501")).await?;
    let workloads=db.select(&format!("SELECT DISTINCT ?workload ?environment ?state WHERE {{ GRAPH {graph} {{
        ?image a:digest {key} . ?w a:uses ?image ; a:workload ?workload ; a:environment ?environment ; a:state ?state }} }} LIMIT 501")).await?;
    Ok(Json(
        json!({"snapshot":record,"components":components,"findings":findings,"workloads":workloads}),
    ))
}
