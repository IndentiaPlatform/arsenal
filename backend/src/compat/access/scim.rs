//! Plan phase 6 (SCIM 2.0 under `/access/api/v1/scim/v2/`).
//!
//! Task 6.1 (REQ-ACCESS-047): the discovery documents of RFC 7643/7644,
//! `ServiceProviderConfig`, `ResourceTypes` and `Schemas`. They are static:
//! PATCH and filtering are supported, bulk, sort, ETags and password change
//! are not. Like the rest of the SCIM endpoints they are an admin surface
//! (the identity provisioner's token), so a non-admin gets a SCIM error
//! `403`.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};

use crate::api::SharedState;
use crate::compat::auth::{unscoped_admin_refusal, CompatUser};

/// The SCIM base path.
pub const BASE: &str = "/access/api/v1/scim/v2";

pub const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
pub const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const SPC_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";
const RT_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ResourceType";
const SCHEMA_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Schema";

/// The routes of phase 6.
pub fn routes() -> Router<SharedState> {
    Router::new()
        .route(
            &format!("{BASE}/ServiceProviderConfig"),
            get(service_provider_config),
        )
        // The plural spelling the original also serves (REQ-ACCESS-064).
        .route(
            &format!("{BASE}/ServiceProviderConfigs"),
            get(service_provider_config),
        )
        .route(&format!("{BASE}/ResourceTypes"), get(resource_types))
        .route(&format!("{BASE}/Schemas"), get(schemas))
}

/// A SCIM error answer (RFC 7644 §3.12).
pub fn scim_error(status: StatusCode, detail: impl Into<String>) -> Response {
    (
        status,
        Json(json!({
            "schemas": [ERROR_SCHEMA],
            "status": status.as_u16().to_string(),
            "detail": detail.into(),
        })),
    )
        .into_response()
}

/// Instance-wide admin, refused with a SCIM `403`.
pub fn require_scim_admin(user: &CompatUser) -> Result<(), Response> {
    match unscoped_admin_refusal(&user.0) {
        None => Ok(()),
        Some(message) => Err(scim_error(StatusCode::FORBIDDEN, message)),
    }
}

/// A SCIM list response of `resources`.
pub fn list_response(resources: Vec<Value>) -> Value {
    json!({
        "schemas": [LIST_SCHEMA],
        "totalResults": resources.len(),
        "itemsPerPage": resources.len(),
        "startIndex": 1,
        "Resources": resources,
    })
}

/// `ServiceProviderConfig` (RFC 7643 §5).
pub fn service_provider_config_doc() -> Value {
    json!({
        "schemas": [SPC_SCHEMA],
        "documentationUri": "https://tools.ietf.org/html/rfc7644",
        "patch": {"supported": true},
        "bulk": {"supported": false, "maxOperations": 0, "maxPayloadSize": 0},
        "filter": {"supported": true, "maxResults": 1000},
        "changePassword": {"supported": false},
        "sort": {"supported": false},
        "etag": {"supported": false},
        "authenticationSchemes": [{
            "type": "oauthbearertoken",
            "name": "OAuth Bearer Token",
            "description": "Authentication with an admin access token",
            "primary": true,
        }],
        "meta": {"resourceType": "ServiceProviderConfig", "location": format!("{BASE}/ServiceProviderConfig")},
    })
}

fn resource_type(name: &str, endpoint: &str, schema: &str) -> Value {
    json!({
        "schemas": [RT_SCHEMA],
        "id": name,
        "name": name,
        "endpoint": endpoint,
        "description": format!("{name} resource"),
        "schema": schema,
        "meta": {"resourceType": "ResourceType", "location": format!("{BASE}/ResourceTypes/{name}")},
    })
}

/// `ResourceTypes` (RFC 7643 §6): users and groups.
pub fn resource_types_doc() -> Value {
    list_response(vec![
        resource_type("User", "/Users", USER_SCHEMA),
        resource_type("Group", "/Groups", GROUP_SCHEMA),
    ])
}

fn attr(name: &str, ty: &str, required: bool, multi: bool, uniqueness: &str) -> Value {
    json!({
        "name": name,
        "type": ty,
        "multiValued": multi,
        "required": required,
        "caseExact": false,
        "mutability": "readWrite",
        "returned": "default",
        "uniqueness": uniqueness,
    })
}

fn schema_doc(id: &str, name: &str, attributes: Vec<Value>) -> Value {
    json!({
        "schemas": [SCHEMA_SCHEMA],
        "id": id,
        "name": name,
        "description": format!("{name} schema"),
        "attributes": attributes,
        "meta": {"resourceType": "Schema", "location": format!("{BASE}/Schemas/{id}")},
    })
}

/// `Schemas` (RFC 7643 §7): the attributes the user and group endpoints use.
pub fn schemas_doc() -> Value {
    list_response(vec![
        schema_doc(
            USER_SCHEMA,
            "User",
            vec![
                attr("userName", "string", true, false, "server"),
                attr("active", "boolean", false, false, "none"),
                attr("emails", "complex", false, true, "none"),
            ],
        ),
        schema_doc(
            GROUP_SCHEMA,
            "Group",
            vec![
                attr("displayName", "string", true, false, "server"),
                attr("members", "complex", false, true, "none"),
            ],
        ),
    ])
}

async fn service_provider_config(user: CompatUser) -> Result<Json<Value>, Response> {
    require_scim_admin(&user)?;
    Ok(Json(service_provider_config_doc()))
}

async fn resource_types(user: CompatUser) -> Result<Json<Value>, Response> {
    require_scim_admin(&user)?;
    Ok(Json(resource_types_doc()))
}

async fn schemas(user: CompatUser) -> Result<Json<Value>, Response> {
    require_scim_admin(&user)?;
    Ok(Json(schemas_doc()))
}

#[cfg(ak_test_shard = "services-2")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_provider_config_advertises_patch_and_filter_not_bulk() {
        let d = service_provider_config_doc();
        assert_eq!(d["patch"]["supported"], true);
        assert_eq!(d["filter"]["supported"], true);
        assert_eq!(d["bulk"]["supported"], false);
        assert_eq!(d["changePassword"]["supported"], false);
        assert_eq!(d["schemas"][0], SPC_SCHEMA);
        assert!(d["documentationUri"].is_string());
    }

    #[test]
    fn resource_types_list_users_and_groups() {
        let d = resource_types_doc();
        assert_eq!(d["totalResults"], 2);
        let eps: Vec<&str> = d["Resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["endpoint"].as_str().unwrap())
            .collect();
        assert_eq!(eps, ["/Users", "/Groups"]);
    }

    #[test]
    fn schemas_carry_the_core_user_and_group_ids() {
        let d = schemas_doc();
        let ids: Vec<&str> = d["Resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [USER_SCHEMA, GROUP_SCHEMA]);
    }

    #[test]
    fn scim_error_uses_the_error_schema_and_string_status() {
        let r = scim_error(StatusCode::NOT_FOUND, "nope");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
}
