//! The OpenID Connect token endpoint (`POST /oidc/token`: authorization code
//! and refresh token grants), revocation (`POST /oidc/revoke`), introspection
//! (`POST /oidc/introspect`) and userinfo (`GET` and `POST /oidc/userinfo`). All of them answer
//! 404 when the provider is off.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use base64::Engine as _;
use http::{header, HeaderMap, HeaderValue, StatusCode};
use serde_json::{json, Value};

use super::{add, Deps, Level};
use crate::accounts::oidc::claims::{self, Scope};
use crate::accounts::oidc::clients::{Client, ClientError, Clients};
use crate::accounts::oidc::flow::GrantError;
use crate::accounts::oidc::refresh::RefreshError;
use crate::accounts::oidc::{tokens, Provider};
use crate::accounts::signin::SignIn;
use crate::accounts::{access, users};
use crate::platform::api::{self, Failure};

/// What the token and userinfo routes need.
#[derive(Clone)]
struct Ctx {
    signin: Arc<SignIn>,
    clients: Arc<Clients>,
    users: Arc<users::Service>,
    access: Option<Arc<access::Service>>,
}

/// Mounts the token and userinfo routes.
pub(super) fn routes(mux: &mut api::Mux, deps: &Deps) {
    let ctx = Ctx {
        signin: Arc::clone(&deps.signin),
        clients: Arc::clone(&deps.oidc_clients),
        users: Arc::clone(&deps.users),
        access: deps.access.clone(),
    };
    let token_ctx = ctx.clone();
    add(mux, "POST /oidc/token", Level::Public, move |request| {
        let ctx = token_ctx.clone();
        async move { token(&ctx, request).await }
    });
    let revoke_ctx = ctx.clone();
    add(mux, "POST /oidc/revoke", Level::Public, move |request| {
        let ctx = revoke_ctx.clone();
        async move { revoke(&ctx, request).await }
    });
    let introspect_ctx = ctx.clone();
    add(
        mux,
        "POST /oidc/introspect",
        Level::Public,
        move |request| {
            let ctx = introspect_ctx.clone();
            async move { introspect(&ctx, request).await }
        },
    );
    for pattern in ["GET /oidc/userinfo", "POST /oidc/userinfo"] {
        let ctx = ctx.clone();
        add(mux, pattern, Level::Public, move |request| {
            let ctx = ctx.clone();
            async move { userinfo(&ctx, request).await }
        });
    }
}

fn provider_off() -> Response {
    api::write_error(
        api::not_found("oidc", "", "this server is not an OpenID Connect provider").into(),
    )
}

/// Marks a response as not cacheable, for every proxy and old client too.
fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// A token endpoint error (RFC 6749 5.2). `invalid_client` is 401, and asks
/// for Basic authentication when the client used it.
fn token_error(error: &str, description: &str, basic: bool) -> Response {
    let status = if error == "invalid_client" {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::BAD_REQUEST
    };
    let mut response = api::write_json(
        status,
        &json!({ "error": error, "error_description": description }),
    );
    if error == "invalid_client" && basic {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"kownip\""),
        );
    }
    response
}

fn is_form(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';').next().is_some_and(|t| {
                t.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        })
}

/// The value of the first pair named `name`.
fn get<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// The first parameter that appears more than once.
fn duplicate(pairs: &[(String, String)]) -> Option<&str> {
    pairs.iter().enumerate().find_map(|(i, (name, _))| {
        pairs[..i]
            .iter()
            .any(|(n, _)| n == name)
            .then_some(name.as_str())
    })
}

/// The id and secret of an `Authorization: Basic` header (RFC 6749 2.3.1:
/// each half is form-urlencoded before it is joined). `None` when the header
/// is absent or not Basic; `Some(Err)` when it is Basic but malformed.
fn basic_credentials(headers: &HeaderMap) -> Option<Result<(String, String), ()>> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decode = |half: &str| {
        percent_encoding::percent_decode_str(&half.replace('+', " "))
            .decode_utf8()
            .ok()
            .map(|s| s.into_owned())
    };
    Some((|| {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(rest.trim())
            .map_err(|_| ())?;
        let text = String::from_utf8(raw).map_err(|_| ())?;
        let (id, secret) = text.split_once(':').ok_or(())?;
        Ok((decode(id).ok_or(())?, decode(secret).ok_or(())?))
    })())
}

async fn token(ctx: &Ctx, request: Request) -> Response {
    let Some(provider) = ctx.signin.oidc() else {
        return no_store(provider_off());
    };
    no_store(match token_inner(ctx, &provider, request).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    })
}

/// A parsed form body and the Basic credentials of the request.
struct Form {
    pairs: Vec<(String, String)>,
    basic: Option<Result<(String, String), ()>>,
}

impl Form {
    /// The value of parameter `name`; an empty value counts as absent.
    fn param(&self, name: &str) -> Option<&str> {
        get(&self.pairs, name).filter(|v| !v.is_empty())
    }
}

/// A refusal, boxed to keep `Result` small.
fn bad(error: &str, description: &str, basic: bool) -> Box<Response> {
    Box::new(token_error(error, description, basic))
}

/// Reads the form body of a token, revoke or introspect request.
async fn read_form(request: Request) -> Result<Form, Box<Response>> {
    if !is_form(request.headers()) {
        return Err(bad(
            "invalid_request",
            "the body must be application/x-www-form-urlencoded",
            false,
        ));
    }
    let basic = basic_credentials(request.headers());
    let (_, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
        return Err(bad(
            "invalid_request",
            "the request body is too large",
            false,
        ));
    };
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(&bytes).into_owned().collect();
    if let Some(name) = duplicate(&pairs) {
        return Err(bad(
            "invalid_request",
            &format!("the parameter {name} is given more than once"),
            false,
        ));
    }
    Ok(Form { pairs, basic })
}

/// Authenticates the client of a token, revoke or introspect request. The
/// inner `Err` is the response to send; the flag says whether the client used
/// Basic authentication.
async fn authenticate_client(
    ctx: &Ctx,
    form: &Form,
) -> Result<Result<(Client, bool), Box<Response>>, Failure> {
    let param = |name: &str| form.param(name);
    let used_basic = form.basic.is_some();
    let (client_id, secret) = match &form.basic {
        Some(Err(())) => {
            return Ok(Err(bad(
                "invalid_client",
                "malformed Basic credentials",
                true,
            )))
        }
        Some(Ok((id, secret))) => {
            if param("client_secret").is_some() {
                return Ok(Err(bad(
                    "invalid_request",
                    "send the client secret in one place only",
                    false,
                )));
            }
            if param("client_id").is_some_and(|body_id| body_id != id) {
                return Ok(Err(bad(
                    "invalid_request",
                    "client_id differs from the Basic credentials",
                    false,
                )));
            }
            let secret = (!secret.is_empty()).then(|| secret.clone());
            (id.clone(), secret)
        }
        None => match (param("client_id"), param("client_secret")) {
            (Some(id), Some(secret)) => (id.to_string(), Some(secret.to_string())),
            (Some(id), None) => (id.to_string(), None),
            (None, _) => return Ok(Err(bad("invalid_request", "client_id is required", false))),
        },
    };
    let invalid_client = |why: &str| Ok(Err(bad("invalid_client", why, used_basic)));
    let client = match ctx.clients.get(&client_id).await {
        Ok(client) => client,
        Err(ClientError::NotFound) => return invalid_client("client authentication failed"),
        Err(e) => return Err(Failure::internal(e)),
    };
    if client.is_public {
        if secret.is_some() {
            return invalid_client("a public client must not send a secret");
        }
    } else {
        let Some(secret) = &secret else {
            return invalid_client("client authentication failed");
        };
        match ctx.clients.check_secret(&client.id, secret).await {
            Ok(true) => {}
            Ok(false) => return invalid_client("client authentication failed"),
            Err(e) => return Err(Failure::internal(e)),
        }
    }
    Ok(Ok((client, used_basic)))
}

async fn token_inner(
    ctx: &Ctx,
    provider: &Provider,
    request: Request,
) -> Result<Response, Failure> {
    let form = match read_form(request).await {
        Ok(form) => form,
        Err(response) => return Ok(*response),
    };
    let (client, used_basic) = match authenticate_client(ctx, &form).await? {
        Ok(authed) => authed,
        Err(response) => return Ok(*response),
    };
    match form.param("grant_type") {
        None => Ok(token_error(
            "invalid_request",
            "grant_type is required",
            used_basic,
        )),
        Some("authorization_code") => {
            authorization_code(ctx, provider, &client, &form.pairs, used_basic).await
        }
        Some("refresh_token") => {
            refresh_token(ctx, provider, &client, &form.pairs, used_basic).await
        }
        Some(_) => Ok(token_error(
            "unsupported_grant_type",
            "only authorization_code and refresh_token are supported",
            used_basic,
        )),
    }
}

async fn authorization_code(
    ctx: &Ctx,
    provider: &Provider,
    client: &Client,
    pairs: &[(String, String)],
    basic: bool,
) -> Result<Response, Failure> {
    let param = |name: &str| get(pairs, name).filter(|v| !v.is_empty());
    let Some(code) = param("code") else {
        return Ok(token_error("invalid_request", "code is required", basic));
    };
    let flow = provider.flow();
    let redeemed = match flow
        .redeem_code(
            code,
            &client.id,
            param("redirect_uri"),
            param("code_verifier"),
        )
        .await
    {
        Ok(redeemed) => redeemed,
        Err(GrantError::InvalidGrant(why)) => {
            return Ok(token_error("invalid_grant", why, basic));
        }
        Err(GrantError::Db(e)) => return Err(Failure::internal(e)),
    };
    let invalid_grant = |why: &str| token_error("invalid_grant", why, basic);
    let user = match ctx.users.by_id(&redeemed.user_id).await {
        Ok(user) => user,
        Err(users::Error::NotFound) => return Ok(invalid_grant("the user is not available")),
        Err(e) => return Err(Failure::internal(e)),
    };
    let (role_ids, role_names) = ctx.roles(&user).await?;
    if user.disabled || !claims::allowed(client, &user, &role_ids) {
        return Ok(invalid_grant("the user is not available"));
    }
    let refresh = provider
        .refresh()
        .issue(
            &redeemed.family_id,
            &client.id,
            &user.id,
            &redeemed.scope,
            redeemed.auth_time.0,
            client.refresh_token_ttl_s,
        )
        .await
        .map_err(Failure::internal)?;
    let Some(refresh) = refresh else {
        return Ok(invalid_grant("invalid, used or expired code"));
    };
    respond_with_tokens(
        provider,
        client,
        &user,
        &role_names,
        &Issued {
            scope: &redeemed.scope,
            family_id: &redeemed.family_id,
            auth_time_ms: redeemed.auth_time.0,
            nonce: redeemed.nonce.as_deref(),
            refresh_token: refresh,
        },
    )
}

/// What a token response carries besides the user and client.
struct Issued<'a> {
    scope: &'a str,
    family_id: &'a str,
    auth_time_ms: i64,
    nonce: Option<&'a str>,
    refresh_token: String,
}

/// Signs the access token (and the ID token with `openid`) and builds the
/// token response (RFC 6749 5.1).
fn respond_with_tokens(
    provider: &Provider,
    client: &Client,
    user: &users::User,
    role_names: &[String],
    issued: &Issued<'_>,
) -> Result<Response, Failure> {
    let scopes = Scope::parse_list(issued.scope);
    let user_claims = claims::user_claims(user, role_names, &scopes);
    let (kid, key) = provider.keys().signer();
    let now_s = provider.flow().now().0 / 1000;
    let auth_time_s = issued.auth_time_ms / 1000;
    let access_token = tokens::access_token(
        (&kid, &key),
        provider.issuer(),
        &client.id,
        &user.id,
        issued.scope,
        issued.family_id,
        auth_time_s,
        client.access_token_ttl_s,
        now_s,
    )
    .map_err(|_| Failure::internal(std::io::Error::other("sign the access token")))?;
    let mut body = json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": client.access_token_ttl_s,
        "scope": issued.scope,
        "refresh_token": issued.refresh_token,
    });
    if scopes.contains(&Scope::OpenId) {
        let id_token = tokens::id_token(
            (&kid, &key),
            provider.issuer(),
            &client.id,
            user_claims,
            auth_time_s,
            issued.nonce,
            &access_token,
            now_s,
        )
        .map_err(|_| Failure::internal(std::io::Error::other("sign the ID token")))?;
        body["id_token"] = Value::from(id_token);
    }
    Ok(api::write_json(StatusCode::OK, &body))
}

/// The `refresh_token` grant (RFC 6749 6).
async fn refresh_token(
    ctx: &Ctx,
    provider: &Provider,
    client: &Client,
    pairs: &[(String, String)],
    basic: bool,
) -> Result<Response, Failure> {
    let param = |name: &str| get(pairs, name).filter(|v| !v.is_empty());
    let Some(presented) = param("refresh_token") else {
        return Ok(token_error(
            "invalid_request",
            "refresh_token is required",
            basic,
        ));
    };
    // The token is rotated only after its scope was looked at, so a request
    // that asks for too much does not use the token up.
    let refresh = provider.refresh();
    let stored = match refresh.find(presented).await.map_err(Failure::internal)? {
        Some(info) if info.client_id == client.id => Some(info),
        _ => None,
    };
    let scope = match (param("scope"), &stored) {
        (Some(wanted), Some(info)) => {
            let have: Vec<&str> = info.scope.split_whitespace().collect();
            let asked: Vec<&str> = wanted.split_whitespace().collect();
            if asked.is_empty() || !asked.iter().all(|s| have.contains(s)) {
                return Ok(token_error(
                    "invalid_scope",
                    "scope must be within the scope of the refresh token",
                    basic,
                ));
            }
            Some(asked.join(" "))
        }
        _ => None,
    };
    let rotated = match refresh
        .rotate(presented, &client.id, client.refresh_token_ttl_s)
        .await
    {
        Ok(rotated) => rotated,
        Err(RefreshError::Invalid(_)) => {
            return Ok(token_error(
                "invalid_grant",
                "invalid, expired or revoked refresh token",
                basic,
            ));
        }
        Err(RefreshError::Db(e)) => return Err(Failure::internal(e)),
    };
    let user = match ctx.users.by_id(&rotated.user_id).await {
        Ok(user) => Some(user),
        Err(users::Error::NotFound) => None,
        Err(e) => return Err(Failure::internal(e)),
    };
    let available = match user {
        Some(user) => {
            let (role_ids, role_names) = ctx.roles(&user).await?;
            (!user.disabled && claims::allowed(client, &user, &role_ids))
                .then_some((user, role_names))
        }
        None => None,
    };
    let Some((user, role_names)) = available else {
        refresh
            .revoke_family(&rotated.family_id)
            .await
            .map_err(Failure::internal)?;
        return Ok(token_error(
            "invalid_grant",
            "the user is not available",
            basic,
        ));
    };
    let scope = scope.unwrap_or_else(|| rotated.scope.clone());
    respond_with_tokens(
        provider,
        client,
        &user,
        &role_names,
        &Issued {
            scope: &scope,
            family_id: &rotated.family_id,
            auth_time_ms: rotated.auth_time,
            nonce: None,
            refresh_token: rotated.token,
        },
    )
}

impl Ctx {
    /// The user's role ids and role names.
    async fn roles(&self, user: &users::User) -> Result<(Vec<String>, Vec<String>), Failure> {
        let Some(access) = &self.access else {
            return Ok((Vec::new(), Vec::new()));
        };
        let ids = access
            .user_roles(&user.id)
            .await
            .map_err(Failure::internal)?;
        let names = access
            .list_roles()
            .await
            .map_err(Failure::internal)?
            .into_iter()
            .filter(|r| ids.contains(&r.id))
            .map(|r| r.name)
            .collect();
        Ok((ids, names))
    }
}

async fn revoke(ctx: &Ctx, request: Request) -> Response {
    let Some(provider) = ctx.signin.oidc() else {
        return no_store(provider_off());
    };
    no_store(match revoke_inner(ctx, &provider, request).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    })
}

/// The access token `token` as claims, when it verifies and was issued to
/// `client_id`.
fn own_access_token(
    provider: &Provider,
    client_id: &str,
    token: &str,
) -> Option<tokens::AccessClaims> {
    let now_s = provider.flow().now().0 / 1000;
    tokens::check_access_token(
        &provider.keys().published(),
        provider.issuer(),
        token,
        now_s,
    )
    .ok()
    .filter(|claims| claims.client_id == client_id)
}

/// RFC 7009. The answer is 200 whatever the token was.
async fn revoke_inner(
    ctx: &Ctx,
    provider: &Provider,
    request: Request,
) -> Result<Response, Failure> {
    let form = match read_form(request).await {
        Ok(form) => form,
        Err(response) => return Ok(*response),
    };
    let (client, basic) = match authenticate_client(ctx, &form).await? {
        Ok(authed) => authed,
        Err(response) => return Ok(*response),
    };
    let Some(token) = form.param("token") else {
        return Ok(token_error("invalid_request", "token is required", basic));
    };
    let refresh = provider.refresh();
    let try_refresh_first = form.param("token_type_hint") != Some("access_token");
    for kind in if try_refresh_first {
        ["refresh_token", "access_token"]
    } else {
        ["access_token", "refresh_token"]
    } {
        let family = if kind == "refresh_token" {
            refresh
                .find(token)
                .await
                .map_err(Failure::internal)?
                .filter(|info| info.client_id == client.id)
                .map(|info| info.family_id)
        } else {
            own_access_token(provider, &client.id, token).map(|claims| claims.family_id)
        };
        if let Some(family) = family {
            refresh
                .revoke_family(&family)
                .await
                .map_err(Failure::internal)?;
            break;
        }
    }
    Ok(Response::new(axum::body::Body::empty()))
}

async fn introspect(ctx: &Ctx, request: Request) -> Response {
    let Some(provider) = ctx.signin.oidc() else {
        return no_store(provider_off());
    };
    no_store(match introspect_inner(ctx, &provider, request).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    })
}

/// Whether `user_id` exists, is enabled and may use `client`.
async fn user_available(ctx: &Ctx, client: &Client, user_id: &str) -> Result<bool, Failure> {
    let user = match ctx.users.by_id(user_id).await {
        Ok(user) => user,
        Err(users::Error::NotFound) => return Ok(false),
        Err(e) => return Err(Failure::internal(e)),
    };
    let (role_ids, _) = ctx.roles(&user).await?;
    Ok(!user.disabled && claims::allowed(client, &user, &role_ids))
}

/// RFC 7662. Only tokens issued to the calling client are reported.
async fn introspect_inner(
    ctx: &Ctx,
    provider: &Provider,
    request: Request,
) -> Result<Response, Failure> {
    let form = match read_form(request).await {
        Ok(form) => form,
        Err(response) => return Ok(*response),
    };
    let (client, basic) = match authenticate_client(ctx, &form).await? {
        Ok(authed) => authed,
        Err(response) => return Ok(*response),
    };
    if client.is_public {
        return Ok(token_error(
            "invalid_client",
            "a public client may not introspect tokens",
            basic,
        ));
    }
    let Some(token) = form.param("token") else {
        return Ok(token_error("invalid_request", "token is required", basic));
    };
    let inactive = || api::write_json(StatusCode::OK, &json!({ "active": false }));
    let issuer = provider.issuer();
    let now_ms = provider.flow().now().0;
    let refresh = provider.refresh();
    let access_first = form.param("token_type_hint") == Some("access_token");
    for kind in if access_first {
        ["access_token", "refresh_token"]
    } else {
        ["refresh_token", "access_token"]
    } {
        if kind == "refresh_token" {
            let Some(info) = refresh
                .find(token)
                .await
                .map_err(Failure::internal)?
                .filter(|info| info.client_id == client.id)
            else {
                continue;
            };
            let live = info.revoked_at.is_none()
                && info.rotated_at.is_none()
                && info.expires_at > now_ms
                && user_available(ctx, &client, &info.user_id).await?;
            if !live {
                return Ok(inactive());
            }
            return Ok(api::write_json(
                StatusCode::OK,
                &json!({
                    "active": true,
                    "token_type": "refresh_token",
                    "client_id": client.id,
                    "sub": info.user_id,
                    "scope": info.scope,
                    "exp": info.expires_at / 1000,
                    "iat": info.created_at / 1000,
                    "iss": issuer,
                }),
            ));
        }
        let Some(claims) = own_access_token(provider, &client.id, token) else {
            continue;
        };
        let live = !refresh
            .family_revoked(&claims.family_id)
            .await
            .map_err(Failure::internal)?
            && user_available(ctx, &client, &claims.sub).await?;
        if !live {
            return Ok(inactive());
        }
        return Ok(api::write_json(
            StatusCode::OK,
            &json!({
                "active": true,
                "token_type": "Bearer",
                "client_id": client.id,
                "sub": claims.sub,
                "scope": claims.scope,
                "exp": claims.exp,
                "iat": claims.iat,
                "iss": issuer,
                "aud": client.id,
            }),
        ));
    }
    Ok(inactive())
}

/// The 401 of userinfo (RFC 6750 3). `error` is left out when the request had
/// no token at all.
fn bearer_failure(status: StatusCode, error: Option<&str>) -> Response {
    let (challenge, body) = match error {
        Some(error) => (
            format!("Bearer error=\"{error}\""),
            json!({ "error": error }),
        ),
        None => ("Bearer".to_string(), json!({ "error": "invalid_token" })),
    };
    let mut response = api::write_json(status, &body);
    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

async fn userinfo(ctx: &Ctx, request: Request) -> Response {
    let Some(provider) = ctx.signin.oidc() else {
        return no_store(provider_off());
    };
    no_store(match userinfo_inner(ctx, &provider, request).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    })
}

async fn userinfo_inner(
    ctx: &Ctx,
    provider: &Provider,
    request: Request,
) -> Result<Response, Failure> {
    let from_header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim().to_string());
    let mut from_body = None;
    if request.method() == http::Method::POST && is_form(request.headers()) {
        let (_, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
            return Ok(bearer_failure(
                StatusCode::BAD_REQUEST,
                Some("invalid_request"),
            ));
        };
        let pairs: Vec<(String, String)> =
            url::form_urlencoded::parse(&bytes).into_owned().collect();
        if duplicate(&pairs).is_some() {
            return Ok(bearer_failure(
                StatusCode::BAD_REQUEST,
                Some("invalid_request"),
            ));
        }
        from_body = get(&pairs, "access_token").map(str::to_string);
    }
    let token = match (from_header, from_body) {
        (Some(_), Some(_)) => {
            return Ok(bearer_failure(
                StatusCode::BAD_REQUEST,
                Some("invalid_request"),
            ))
        }
        (Some(token), None) | (None, Some(token)) => token,
        (None, None) => return Ok(bearer_failure(StatusCode::UNAUTHORIZED, None)),
    };
    let invalid = || bearer_failure(StatusCode::UNAUTHORIZED, Some("invalid_token"));
    let now_s = provider.flow().now().0 / 1000;
    let Ok(checked) = tokens::check_access_token(
        &provider.keys().published(),
        provider.issuer(),
        &token,
        now_s,
    ) else {
        return Ok(invalid());
    };
    if provider
        .refresh()
        .family_revoked(&checked.family_id)
        .await
        .map_err(Failure::internal)?
    {
        return Ok(invalid());
    }
    let client = match ctx.clients.get(&checked.client_id).await {
        Ok(client) => client,
        Err(ClientError::NotFound) => return Ok(invalid()),
        Err(e) => return Err(Failure::internal(e)),
    };
    let user = match ctx.users.by_id(&checked.sub).await {
        Ok(user) => user,
        Err(users::Error::NotFound) => return Ok(invalid()),
        Err(e) => return Err(Failure::internal(e)),
    };
    let (role_ids, role_names) = ctx.roles(&user).await?;
    if user.disabled || !claims::allowed(&client, &user, &role_ids) {
        return Ok(invalid());
    }
    let scopes = Scope::parse_list(&checked.scope);
    Ok(api::write_json(
        StatusCode::OK,
        &Value::Object(claims::user_claims(&user, &role_names, &scopes)),
    ))
}
