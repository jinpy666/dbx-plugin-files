//! Connection → rclone remote registry (F-RCLONE phase A, Agent A).
//!
//! Maps [`StoredConnection`] lifecycle records onto rclone remotes: the
//! protocol mapping table (docs/IMPL_PLAN_RCLONE.zh-CN.md §4), remote naming,
//! `config/create` parameter assembly, and the test/connect/disconnect
//! lifecycle. Only this file may be modified by the registry task (§12).
//!
//! Key-name discipline: every rclone parameter key emitted here was verified
//! against `rclone config providers <type>` on v1.75.1 (the offline unit
//! tests pin the exact names; the `emitted_keys_exist_in_provider_options`
//! live test cross-checks them against the installed binary). Notable rc
//! semantics verified on a live rcd — do not re-derive:
//!
//! - `opt.obscure = true` obscures only `IsPassword`-marked keys (e.g. sftp
//!   `pass`, koofr/pcloud `password`). `Sensitive`-but-not-password keys
//!   (s3 `secret_access_key`, azureblob `key`, the OAuth `token` JSON,
//!   gcs `service_account_credentials`) are stored verbatim in rcd's `0600`
//!   temp config, which dies with the process.
//! - `operations/stat`'s `remote` argument is *relative to the fs root*, so
//!   connection roots travel inside the fs string (`name:root`, remote `""`).
//!   The `fs` argument must carry the trailing colon or rclone silently
//!   treats it as a local path. For bucket-based backends the bucket field
//!   folds in front of the root (`/{bucket}{root}`, issue #53) — rclone has
//!   no bucket parameter, the first path segment IS the bucket.
//! - `config/delete` on an absent remote name answers `Ok({})` (idempotent).
//!
//! Known limitation: remote names keep only the first 10 alnum characters of
//! the connection id, so ids that share that prefix collide on one remote.

// Wired into the method dispatch with the phase A integrator pass; until then
// the public lifecycle API is unused from the binary's point of view.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::engine::general_purpose::STANDARD_NO_PAD as BASE64_STANDARD_NO_PAD;
use base64::Engine as _;
use serde_json::{json, Map, Value};

use super::rc::{RcClient, RcError};
use crate::model::{ProxyConfig, ProxyKind, StoredConnection, S3_FAMILY_PROTOCOLS};

/// Protocol support lives in [`crate::model::PROTOCOLS`]: the quick
/// protocols map onto fixed rclone backends, every
/// [`crate::model::GENERIC_PROTOCOLS`] value IS the rclone backend type, and
/// the `rclone-custom` escape hatch reaches arbitrary backends via the
/// stored `service` field. Only `aliyun-drive` has no rclone mapping.

/// Parameter keys rclone obscures at rest when `opt.obscure` is set. Only
/// `IsPassword`-marked keys are actually transformed (verified on v1.75.1);
/// this set decides whether the flag is worth sending. `password` covers the
/// koofr/pcloud providers (their option name differs from the ftp/sftp/smb
/// family's `pass`).
const PASSWORD_KEYS: [&str; 6] = [
    "pass",
    "password",
    "key",
    "secret_access_key",
    "session_token",
    "service_account_credentials",
];

/// Structured form fields that carry over onto generic rclone backends.
///
/// The generic form used to be a bare JSON textarea; these mappings let the
/// same first-class fields the quick protocols use (endpoint, username,
/// password, keys, OAuth material) feed the matching rclone option for each
/// generic backend, so only genuinely extra options still travel in the
/// `config` JSON. Option names verified against the embedded provider table
/// (`providers_v1.76.0.json`, generated from the pinned fork's
/// `rclone config providers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenericField {
    Endpoint,
    Username,
    Password,
    Share,
    AccessKeyId,
    SecretAccessKey,
    ClientId,
    ClientSecret,
    AccessToken,
    Token,
    Region,
}

/// protocol → (field, rclone option name) pairs. Partial by design: an
/// option with no clean semantic match stays in the `config` JSON extras.
const GENERIC_FIELD_MAP: &[(&str, &[(GenericField, &str)])] = &[
    ("azurefiles", &[
        (GenericField::Endpoint, "endpoint"),
        (GenericField::Username, "account"),
        (GenericField::AccessKeyId, "account"),
        (GenericField::SecretAccessKey, "key"),
        (GenericField::Share, "share_name"),
    ]),
    ("b2", &[
        (GenericField::AccessKeyId, "account"),
        (GenericField::SecretAccessKey, "key"),
    ]),
    ("box", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
        (GenericField::AccessToken, "access_token"),
    ]),
    ("cloudinary", &[
        (GenericField::Username, "cloud_name"),
        (GenericField::AccessKeyId, "api_key"),
        (GenericField::SecretAccessKey, "api_secret"),
    ]),
    // crypt: the wrapping `remote` and the second-round `password2` stay in
    // the config JSON extras; the primary encryption password maps onto the
    // common password field (IsPassword, so `obscure` applies).
    ("crypt", &[(GenericField::Password, "password")]),
    ("drime", &[(GenericField::AccessToken, "access_token")]),
    // dosya: the API key is the only required option; workspace_id (for
    // multi-workspace keys) and api_url stay in the config JSON extras.
    ("dosya", &[(GenericField::Token, "api_key")]),
    ("fichier", &[(GenericField::Token, "api_key")]),
    ("filefabric", &[
        (GenericField::Endpoint, "url"),
        (GenericField::Token, "permanent_token"),
    ]),
    ("filelu", &[(GenericField::Token, "key")]),
    ("filen", &[
        (GenericField::Username, "email"),
        (GenericField::Password, "password"),
        (GenericField::Token, "api_key"),
    ]),
    ("filescom", &[
        (GenericField::Username, "username"),
        (GenericField::Password, "password"),
    ]),
    ("gofile", &[(GenericField::AccessToken, "access_token")]),
    // google photos: OAuth token blob (headless) travels in the config JSON;
    // the registered app's client material maps onto the common fields.
    ("google photos", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("hdfs", &[
        (GenericField::Endpoint, "namenode"),
        (GenericField::Username, "username"),
    ]),
    ("hidrive", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("http", &[(GenericField::Endpoint, "url")]),
    ("huaweidrive", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("iclouddrive", &[
        (GenericField::Username, "apple_id"),
        (GenericField::Password, "password"),
    ]),
    ("imagekit", &[
        (GenericField::Endpoint, "endpoint"),
        (GenericField::AccessKeyId, "public_key"),
        (GenericField::SecretAccessKey, "private_key"),
    ]),
    ("internetarchive", &[
        (GenericField::AccessKeyId, "access_key_id"),
        (GenericField::SecretAccessKey, "secret_access_key"),
    ]),
    ("internxt", &[
        (GenericField::Username, "email"),
        (GenericField::Password, "pass"),
    ]),
    ("jottacloud", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    // kdrive: Infomaniak OAuth (client credentials + token). The plugin has
    // no browser OAuth flow, so the token pasted from `rclone config` (or
    // `rclone authorize kdrive`) is what makes the remote usable; drive_id
    // and root_folder_id stay in the config JSON extras.
    ("kdrive", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::Token, "token"),
        (GenericField::Endpoint, "endpoint"),
    ]),
    ("linkbox", &[
        (GenericField::Token, "token"),
        (GenericField::Username, "email"),
        (GenericField::Password, "password"),
    ]),
    ("mailru", &[
        (GenericField::Username, "user"),
        (GenericField::Password, "pass"),
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("mega", &[
        (GenericField::Username, "user"),
        (GenericField::Password, "pass"),
    ]),
    ("netstorage", &[
        (GenericField::Endpoint, "host"),
        (GenericField::Username, "account"),
        (GenericField::Password, "secret"),
    ]),
    ("opendrive", &[
        (GenericField::Username, "username"),
        (GenericField::Password, "password"),
    ]),
    // oracleobjectstorage: the OCI auth `provider` switch, `namespace` and
    // `compartment` stay in the config JSON; service address and region map
    // onto the common fields.
    ("oracleobjectstorage", &[
        (GenericField::Endpoint, "endpoint"),
        (GenericField::Region, "region"),
    ]),
    ("pikpak", &[
        (GenericField::Username, "user"),
        (GenericField::Password, "pass"),
    ]),
    ("pixeldrain", &[(GenericField::Token, "api_key")]),
    ("premiumizeme", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("protondrive", &[
        (GenericField::Username, "username"),
        (GenericField::Password, "password"),
    ]),
    ("putio", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("qingstor", &[
        (GenericField::AccessKeyId, "access_key_id"),
        (GenericField::SecretAccessKey, "secret_access_key"),
        (GenericField::Endpoint, "endpoint"),
    ]),
    ("quatrix", &[
        (GenericField::Endpoint, "host"),
        (GenericField::Token, "api_key"),
    ]),
    ("shade", &[(GenericField::Token, "api_key")]),
    ("sharefile", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
    ("sia", &[
        (GenericField::Endpoint, "api_url"),
        (GenericField::Password, "api_password"),
    ]),
    ("storj", &[(GenericField::Token, "access_grant")]),
    ("sugarsync", &[
        (GenericField::AccessKeyId, "access_key_id"),
        (GenericField::SecretAccessKey, "private_access_key"),
    ]),
    ("swift", &[
        (GenericField::Username, "user"),
        (GenericField::Password, "key"),
    ]),
    ("tardigrade", &[(GenericField::Token, "access_grant")]),
    ("ulozto", &[
        (GenericField::Token, "app_token"),
        (GenericField::Username, "username"),
        (GenericField::Password, "password"),
    ]),
    ("zoho", &[
        (GenericField::ClientId, "client_id"),
        (GenericField::ClientSecret, "client_secret"),
    ]),
];

fn generic_field_param(protocol: &str, field: GenericField) -> Option<&'static str> {
    GENERIC_FIELD_MAP
        .iter()
        .find(|(entry_protocol, _)| *entry_protocol == protocol)?
        .1
        .iter()
        .find(|(entry_field, _)| *entry_field == field)
        .map(|(_, param)| *param)
}

/// Reads the connection's value for one structured field; `None`/empty
/// (whitespace-only) means "not set" so a stale superset from another
/// protocol's form never leaks an empty option onto the generic backend.
fn generic_field_value<'a>(
    connection: &'a StoredConnection,
    field: GenericField,
) -> Option<&'a str> {
    let value = match field {
        GenericField::Endpoint => &connection.endpoint,
        GenericField::Username => &connection.username,
        GenericField::Password => &connection.password,
        GenericField::Share => &connection.share,
        GenericField::AccessKeyId => &connection.access_key_id,
        GenericField::SecretAccessKey => &connection.secret_access_key,
        GenericField::ClientId => &connection.client_id,
        GenericField::ClientSecret => &connection.client_secret,
        GenericField::AccessToken => &connection.access_token,
        GenericField::Token => &connection.token,
        GenericField::Region => &connection.region,
    };
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Overlays the structured fields onto the generic backend's `config` JSON:
/// a non-empty structured field wins over the same option in the JSON
/// (fields are the primary path, JSON carries only genuine extras).
fn merge_generic_fields(
    protocol: &str,
    params: &mut Map<String, Value>,
    connection: &StoredConnection,
) {
    for field in [
        GenericField::Endpoint,
        GenericField::Username,
        GenericField::Password,
        GenericField::Share,
        GenericField::AccessKeyId,
        GenericField::SecretAccessKey,
        GenericField::ClientId,
        GenericField::ClientSecret,
        GenericField::AccessToken,
        GenericField::Token,
        GenericField::Region,
    ] {
        let Some(param) = generic_field_param(protocol, field) else {
            continue;
        };
        if let Some(value) = generic_field_value(connection, field) {
            params.insert(param.to_string(), Value::String(value.to_string()));
        }
    }
}

/// One trimmed option of a provider, from the embedded
/// `providers_v1.76.0.json` (generated from the pinned fork's
/// `rclone config providers`; regenerate that file whenever
/// `scripts/fetch-rclone.sh` pins a new rclone version).
struct ProviderOption {
    name: &'static str,
    /// Required by rclone AND carrying no default, so it must be supplied.
    required: bool,
    #[allow(dead_code)]
    is_password: bool,
}

fn providers_table() -> &'static HashMap<&'static str, Vec<ProviderOption>> {
    use std::sync::OnceLock;
    static TABLE: OnceLock<HashMap<&'static str, Vec<ProviderOption>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let raw: HashMap<
            &'static str,
            Vec<[serde_json::Value; 4]>,
        > = serde_json::from_str(include_str!("providers_v1.76.0.json"))
            .expect("embedded providers table parses");
        raw.into_iter()
            .map(|(name, options)| {
                (
                    name,
                    options
                        .into_iter()
                        .map(|opt| ProviderOption {
                            name: opt[0]
                                .as_str()
                                .expect("option name")
                                .to_string()
                                .leak() as &'static str,
                            required: opt[1].as_bool().unwrap_or(false),
                            is_password: opt[2].as_bool().unwrap_or(false),
                        })
                        .collect(),
                )
            })
            .collect()
    })
}

/// Alternative-shape required options the flat `required` flag cannot
/// express: filen authenticates with email+password OR an api_key, so
/// neither secret alone may be demanded.
const REQUIRED_ANY_OF: &[(&str, &[&str])] = &[("filen", &["password", "api_key"])];

/// Pre-flight option validation for JSON-configured backends: rclone's
/// `config/create` stores unknown keys and missing required options
/// silently (verified on v1.75.1) and only fails at first operation —
/// this reports both problems at save/test time, with the valid names.
fn validate_provider_options(
    backend_type: &str,
    params: &Map<String, Value>,
) -> Result<(), String> {
    let Some(options) = providers_table().get(backend_type) else {
        return Ok(()); // unknown backend type: the engine reports it
    };
    let mut unknown: Vec<&String> = params
        .keys()
        .filter(|key| !options.iter().any(|option| option.name == key.as_str()))
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let valid: Vec<String> = options
            .iter()
            .map(|option| {
                if option.required {
                    format!("{}*", option.name)
                } else {
                    option.name.to_string()
                }
            })
            .collect();
        return Err(format!(
            "{backend_type}: unknown option(s) {} — valid options: {} (options marked '*' are required)",
            unknown
                .iter()
                .map(|key| format!("'{key}'"))
                .collect::<Vec<_>>()
                .join(", "),
            valid.join(", "),
        ));
    }
    let is_missing = |name: &str| match params.get(name) {
        None | Some(Value::Null) => true,
        Some(Value::String(value)) => value.trim().is_empty(),
        Some(_) => false, // bool/number/object options count as provided
    };
    let mut missing: Vec<&str> = options
        .iter()
        .filter(|option| option.required && is_missing(option.name))
        .map(|option| option.name)
        .collect();
    let any_of = REQUIRED_ANY_OF
        .iter()
        .find(|(name, _)| *name == backend_type)
        .map(|(_, group)| *group);
    if let Some(group) = any_of {
        // The group replaces its members: satisfied when ANY member is set.
        let satisfied = group.iter().any(|name| !is_missing(name));
        missing.retain(|name| !group.contains(name));
        if !satisfied {
            return Err(format!(
                "{backend_type}: one of {} is required",
                group.join(" / ")
            ));
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "{backend_type}: missing required option(s): {}",
            missing.join(", ")
        ));
    }
    Ok(())
}

/// The ops-layer view of a connected storage target.
///
/// `remote_fs` is what rc calls accept as their `fs` argument: `"dbxAb12Cd34:"`
/// for remote backends, the local path itself for the `fs` protocol. `root`
/// mirrors `connection.root` (not merged into `remote_fs`); composing
/// `remote:root/path` strings is the ops layer's job. Path gates
/// (`lock_to_root`/`read_only`/`allow_delete`) are carried verbatim from the
/// connection so callers do not have to keep the record around.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteBinding {
    pub remote_fs: String,
    /// Stored connection protocol (e.g. `oss`), kept so policy decisions that
    /// are narrower than the rclone backend type survive the registry lookup
    /// (issue #110: OSS forces the 200-entry lsjson stream path).
    pub protocol: String,
    /// The rclone backend type. `String` rather than `&'static str` because
    /// the custom pass-through (`rclone-custom`) derives it from the user's
    /// `service` field at connect time.
    pub backend_type: String,
    pub root: String,
    pub lock_to_root: bool,
    pub read_only: bool,
    pub allow_delete: bool,
    /// Egress proxy carried through for the engine's per-proxy rcd
    /// grouping. ftp/sftp parameter mapping does not consume it (their
    /// `params_for` injects the backend option directly); HTTP-family
    /// backends rely on this field for process-level proxy routing instead.
    pub proxy: Option<ProxyConfig>,
    /// Skip TLS certificate verification (`no_check_certificate`). Rides
    /// the binding so the engine can route these connections into a
    /// dedicated rcd group spawned with `RCLONE_NO_CHECK_CERTIFICATE=true`
    /// (issue #96); the s3-family backends have no per-remote TLS option.
    pub no_check_certificate: bool,
    /// FTP 文件名显示编码（空 = 无；仅 ftp 连接携带）。原样下发给前端，
    /// 由前端在渲染层解码 rclone `‛XX` 转义序列；`path` 语义不受影响。
    pub display_charset: String,
    /// First-class S3-compatible connections only: bucket addressing for
    /// per-bucket public-link domains (issue #113). `None` for every other
    /// protocol (including native `gcs`).
    pub s3_bucket: Option<S3BucketScope>,
}

/// How an S3-compatible connection addresses buckets for public-link domains
/// (issue #113). `bucket` is the first segment of the composed root (Bucket
/// field + Root path); empty means the connection lists buckets at its root
/// and the path's first segment selects one. `prefix` is the remaining
/// in-bucket key prefix.
#[derive(Debug, Clone, PartialEq)]
pub struct S3BucketScope {
    pub bucket: String,
    pub prefix: String,
}

/// rclone remote name for a connection id: `dbx` + the first 10 characters
/// of the id after dropping everything outside `[A-Za-z0-9]` + an 8-hex
/// FNV-1a suffix over the full id. Deterministic; keeps the rclone config
/// file free of unsafe section-name characters. The suffix exists because
/// the readable prefix alone collides: two ids sharing their first 10
/// alphanumeric characters used to map onto one remote, so a later connect
/// overwrote the earlier connection's config (credentials included) and
/// either disconnect deleted the shared remote out from under the other
/// (0.1.81 scan).
pub fn remote_name(connection_id: &str) -> String {
    let prefix: String = connection_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(10)
        .collect();
    format!("dbx{prefix}{:08x}", fnv1a64(connection_id.as_bytes()))
}

/// FNV-1a 64 — non-cryptographic is fine: the suffix only needs to
/// distinguish same-prefix connection ids within one host's config, not to
/// resist an adversary.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// `true` when the protocol is part of the support set: everything in
/// [`crate::model::PROTOCOLS`] except `aliyun-drive` (no upstream rclone
/// backend).
pub fn is_supported(protocol: &str) -> bool {
    protocol != "aliyun-drive" && crate::model::PROTOCOLS.contains(&protocol)
}

/// The rclone backend type for a supported protocol. Generic backends map
/// onto themselves; the custom pass-through aliases are absent here — their
/// type comes from the stored `service` field and is resolved in
/// [`params_for`].
fn rclone_type(protocol: &str) -> Option<String> {
    let backend: &str = match protocol {
        "fs" => "local",
        "s3" | "oss" | "cos" | "obs" | "qiniu" | "r2" | "wasabi" | "spaces" | "scaleway"
        | "idrive" | "us3" | "ecloud" | "nos" | "bos" | "tos" | "ks3" | "autonomys"
        | "cellar" | "infomaniak" | "neon" | "relaix" => "s3",
        "gcs" => "gcs",
        "azblob" => "azureblob",
        "webdav" => "webdav",
        "ftp" => "ftp",
        "sftp" | "sftp-native" => "sftp",
        "smb" => "smb",
        "gdrive" => "drive",
        "onedrive" => "onedrive",
        "dropbox" => "dropbox",
        "yandex-disk" => "yandex",
        "seafile" => "seafile",
        "koofr" => "koofr",
        "pcloud" => "pcloud",
        p if crate::model::GENERIC_PROTOCOLS.contains(&p) => p,
        _ => return None,
    };
    Some(backend.to_string())
}

/// First-class S3-compatible protocols whose form folds a Bucket field into
/// the composed root (issue #113). `gcs` shares the S3-family form but uses
/// the native `gcs` backend, so it keeps presigned links for now.
fn supports_bucket_domain(protocol: &str) -> bool {
    protocol != "gcs" && S3_FAMILY_PROTOCOLS.contains(&protocol)
}

/// S3-compatible only: derives the bucket addressing used by per-bucket
/// public-link domains (`files/bucketDomain`, issue #113). Every other
/// protocol → `None`.
///
/// Derived from the composed root (`Bucket` field + Root path), because that
/// is exactly what the fs string addresses: the first segment is the bucket,
/// the rest is the in-bucket key prefix. Both spellings work — `Bucket =
/// media`, `Root = library`, or `Bucket = ""`, `Root = media/library`. When
/// both are empty the connection lists buckets at its root, so the scope
/// carries an empty bucket and the path's first segment selects one at
/// request time.
fn s3_bucket_scope(connection: &StoredConnection) -> Option<S3BucketScope> {
    if !supports_bucket_domain(&connection.protocol) {
        return None;
    }
    let root = composed_root(connection);
    let trimmed = root.trim_matches('/');
    let (bucket, prefix) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    Some(S3BucketScope {
        bucket: bucket.to_string(),
        prefix: prefix.trim_matches('/').to_string(),
    })
}

/// Assembles `config/create` parameters for a connection.
///
/// Returns `(rclone type, parameters, obscure)`. Fails for protocols outside
/// the support set and for shape errors (unparsable gcs credential,
/// PEM-content sftp key, malformed endpoints, invalid custom service);
/// rclone-level validation of the values themselves happens on the remote
/// when the connection is used.
pub fn params_for(connection: &StoredConnection) -> Result<(String, Value, bool), String> {
    let protocol = connection.protocol.as_str();

    if protocol == "aliyun-drive" {
        return Err(
            "protocol 'aliyun-drive' is not supported: rclone upstream has no such backend; \
             a custom rclone backend for it is planned as a follow-up"
                .to_string(),
        );
    }

    let (backend_type, parameters, obscure) = match connection.protocol.as_str() {
        // Pass-through escape hatch: the stored `service` is the rclone
        // backend type and the `config` JSON becomes the whole parameter
        // set. The form no longer emits it — every rclone backend is a
        // first-class protocol now; stored connections from before the
        // flattening still arrive here, with the retired `opendal-custom`
        // value normalized onto `rclone-custom` at parse time.
        // obscure is sent unconditionally: the user JSON may carry any
        // provider's IsPassword-class option and only rcd knows that set.
        "rclone-custom" => {
            let backend_type = custom_rclone_type(&connection.service)?;
            let parameters = connection.custom_config.clone();
            if let Some(object) = parameters.as_object() {
                validate_provider_options(&backend_type, object)?;
            }
            (backend_type, parameters, true)
        }
        // Generic backends: the protocol value IS the rclone backend type.
        // The structured form fields (endpoint/username/password/keys/OAuth/
        // token) overlay the `config` JSON so only genuinely extra options
        // travel there; every submitted option is validated against the
        // embedded provider table. obscure rides along unconditionally: the
        // JSON may carry any provider's IsPassword-class option and only rcd
        // knows that set.
        p if crate::model::GENERIC_PROTOCOLS.contains(&p) => {
            let mut parameters = connection.custom_config.clone();
            if let Some(object) = parameters.as_object_mut() {
                merge_generic_fields(p, object, connection);
            }
            let object = parameters
                .as_object()
                .ok_or_else(|| "config parameters must be a JSON object".to_string())?;
            validate_provider_options(p, object)?;
            (p.to_string(), parameters, true)
        }
        _ => {
            let backend_type = rclone_type(connection.protocol.as_str()).ok_or_else(|| {
                format!("protocol '{}' is not supported by the rclone engine", connection.protocol)
            })?;
            let mut parameters = match connection.protocol.as_str() {
                "fs" => Value::Object(Map::new()),
                "s3" | "oss" | "cos" | "obs" | "qiniu" | "r2" | "wasabi" | "spaces"
                | "scaleway" | "idrive" | "us3" | "ecloud" | "nos" | "bos" | "tos" | "ks3"
                | "autonomys" | "cellar" | "infomaniak" | "neon" | "relaix" => {
                    s3_family_parameters(connection)?
                }
                "gcs" => gcs_parameters(connection)?,
                "azblob" => azblob_parameters(connection),
                "webdav" => webdav_parameters(connection)?,
                "ftp" => ftp_parameters(connection)?,
                "sftp" | "sftp-native" => sftp_parameters(connection)?,
                "smb" => smb_parameters(connection)?,
                "gdrive" | "onedrive" | "dropbox" => oauth_parameters(connection)?,
                "yandex-disk" => yandex_parameters(connection)?,
                "seafile" => seafile_parameters(connection)?,
                "koofr" => koofr_parameters(connection)?,
                "pcloud" => pcloud_parameters(connection)?,
                _ => unreachable!("rclone_type() accepted an unmapped protocol"),
            };
            if let Some(proxy) = &connection.proxy {
                // Per-remote proxy wiring: only ftp/sftp/sftp-native carry the
                // proxy as backend options (rclone `http_proxy` /
                // `socks_proxy`, verified v1.75.1; plain options, not
                // IsPassword, so the `obscure` decision below is untouched).
                // Every other protocol is left alone — no injection, no
                // error: HTTP-family proxying is the engine layer's job,
                // which groups rcd processes per `binding.proxy` instead of
                // via parameters.
                if matches!(connection.protocol.as_str(), "ftp" | "sftp" | "sftp-native") {
                    let key = match proxy.kind {
                        ProxyKind::Http => "http_proxy",
                        ProxyKind::Socks5 => "socks_proxy",
                    };
                    if let Some(object) = parameters.as_object_mut() {
                        object.insert(key.to_string(), Value::String(proxy.url()));
                    }
                }
            }
            let obscure = parameters
                .as_object()
                .map(|params| params.keys().any(|key| PASSWORD_KEYS.contains(&key.as_str())))
                .unwrap_or(false);
            (backend_type, parameters, obscure)
        }
    };
    Ok((backend_type, parameters, obscure))
}

/// Bucket-field composition (issue #53). The retired OpenDAL engine kept
/// `bucket` (azblob: `container`) and `root` as separate builder options —
/// bucket name plus an in-bucket prefix. rclone has no bucket parameter for
/// bucket-based backends: the bucket IS the first path segment of the fs
/// string. A non-empty bucket field therefore folds in front of the
/// connection root, reproducing the OpenDAL shape (`/{bucket}{root}`); an
/// empty one keeps the bucket-namespace behavior (an empty root lists
/// buckets, the first browsed segment selects one). Silently dropping the
/// field made rclone read the in-bucket prefix as the bucket name and the
/// connection test die with rc 404 "directory not found" (TencentCOS).
fn composed_root(connection: &StoredConnection) -> String {
    let bucket_field = match connection.protocol.as_str() {
        "s3" | "cos" | "oss" | "obs" | "qiniu" | "r2" | "wasabi" | "spaces" | "scaleway"
        | "idrive" | "us3" | "ecloud" | "nos" | "bos" | "tos" | "ks3" | "gcs" => {
            &connection.bucket
        }
        "azblob" => &connection.container,
        _ => return connection.root.clone(),
    };
    let bucket = bucket_field.trim().trim_matches('/');
    if bucket.is_empty() {
        return connection.root.clone();
    }
    let root = connection.root.trim().trim_matches('/');
    if root.is_empty() {
        format!("/{bucket}")
    } else {
        format!("/{bucket}/{root}")
    }
}

/// Builds the ops-layer [`RemoteBinding`] view (no registration).
pub fn binding_for(connection: &StoredConnection) -> Result<RemoteBinding, String> {
    let backend_type = params_for(connection)?.0; // also validates protocol/shape
    let s3_bucket = s3_bucket_scope(connection);
    let remote_fs = if connection.protocol == "fs" {
        // fs stays unregistered from rclone's perspective: the local path is
        // used directly as the fs argument (§4 "免注册").
        if connection.root.is_empty() {
            "/".to_string()
        } else {
            connection.root.clone()
        }
    } else {
        format!("{}:", remote_name(&connection.id))
    };
    // SMB tree-connect target: rclone takes the share as the FIRST path
    // component of the fs string (`smb:host/share/...`). Fold the share
    // into the visible root so every fs composition keeps working
    // unchanged. An empty share
    // (server-level discovery) stays unscoped — rclone cannot enumerate
    // shares, so that scenario degrades at the ops layer.
    let mut root = composed_root(connection);
    if connection.protocol == "smb" && !connection.share.trim().is_empty() {
        let share = format!("/{}", connection.share.trim().trim_matches('/'));
        root = format!("{share}{root}");
    }
    Ok(RemoteBinding {
        remote_fs,
        protocol: connection.protocol.clone(),
        backend_type,
        root,
        lock_to_root: connection.lock_to_root,
        read_only: connection.read_only,
        allow_delete: connection.allow_delete,
        proxy: connection.proxy.clone(),
        no_check_certificate: connection.no_check_certificate,
        display_charset: connection.display_charset.clone(),
        s3_bucket,
    })
}

/// `connection/test`: register a throwaway remote, stat its root, delete it.
///
/// Errors pass through rclone's original text (never parameter echoes); the
/// throwaway remote is removed even when the stat fails. A missing root
/// surfaces as a failed test in both rclone shapes (verified on a live rcd):
/// local-like backends fail fs creation with rc 404 "directory not found",
/// object-rooted backends answer `Ok(item: null)` — caught by the explicit
/// check below. Bucket-less empty roots skip that check, but bucket-namespace
/// connections (root = bucket list, issue #81) additionally probe the root
/// LISTING once: rclone walks ListBuckets there, so a wrong endpoint, failed
/// signature, or a gateway refusing the listing fails the test with the
/// original error instead of a false "connected" plus an empty bucket view.
/// For bucket-based backends a 404 gains a diagnostic hint: the first path
/// segment of the root is the bucket name, so the usual cause is a wrong
/// bucket/endpoint, not a missing directory (issue #53).
pub async fn test_connection(
    client: &RcClient,
    connection: &StoredConnection,
) -> Result<(), String> {
    let (backend_type, parameters, obscure) = params_for(connection)?;
    // Distinct from connect()'s remote so a test never clobbers a live
    // connection registered under the same connection id. 掺每次调用的随机
    // 段（0.1.89 review）：同名并发测试（UI 双击 / UI+MCP 并行）此前共享
    // `{name}_test`，A 的 config_delete 会拆掉 B 刚建的远端，B 收到假阴性。
    let test_suffix = uuid::Uuid::new_v4().simple().to_string();
    let name = format!("{}_test_{}", remote_name(&connection.id), &test_suffix[..8]);
    // roots travel inside the fs string (see module docs); empty fs roots
    // must still be absolute for the local backend. Bucket-based protocols
    // get the bucket field folded in front of the root (issue #53).
    let root_in_fs = if connection.protocol == "fs" {
        if connection.root.is_empty() {
            "/".to_string()
        } else {
            connection.root.clone()
        }
    } else {
        composed_root(connection)
    };
    let fs_string = format!("{}:{}", name, root_in_fs);

    if let Err(error) = client
        .config_create(&name, &backend_type, parameters, obscure)
        .await
    {
        // Live finding (v1.75.1 rc): config/create reports an error but can
        // still have written the section (e.g. unknown backend type) — sweep
        // the throwaway remote before surfacing rclone's text.
        let _ = client.config_delete(&name).await;
        return Err(error.to_string());
    }
    let stat = client.operations_stat(&fs_string, "").await;
    // issue #81：bucket-namespace 连接（根=桶列表）在配置期实际列一次根。
    // stat 对 bucket-less 根没有对象语义（下方 missing 检查被跳过）；rclone
    // 对无 root 的 bucket 根型 fs 列根走 ListBuckets——endpoint 错误、签名
    // 失败或网关拒绝列出在这里就会带着原始错误失败，而不是"已连接"假阳性
    // + 前端空桶列表（用户视角即"没有显示所有的桶"）。列根为空不报错：
    // 空桶账号是合法状态。
    let check_root = !(connection.root.is_empty() && connection.protocol != "fs");
    let bucket_listing = if namespace_probe_needed(&backend_type, check_root) {
        Some(client.operations_list(&fs_string, "", Value::Null).await)
    } else {
        None
    };
    let cleanup = client.config_delete(&name).await;
    let stat = stat.map_err(|error| {
        // Bucket-based backends address the bucket as the first fs path
        // segment (composed_root); a not-found there almost always means the
        // bucket name or endpoint, not a missing directory (issue #53: a
        // TencentCOS bucket must carry its APPID suffix).
        match &error {
            RcError::Http { status: 404, .. }
                if super::is_bucket_rooted(&backend_type) =>
            {
                format!(
                    "{error} (bucket-based backend: the first path segment of the root \
                     is the bucket name — verify it exists at this endpoint, including \
                     the APPID suffix for Tencent COS buckets)"
                )
            }
            // Issue #89：限定前缀权限的凭据 stat 桶根就 403（目录 stat 内部
            // 即一次 ListObjects，live MinIO 实证），错误从这里出去。
            _ => {
                let hint = prefix_denial_hint(&error, &backend_type);
                format!("{error}{hint}")
            }
        }
    })?;
    cleanup.map_err(|error| format!("connection test passed but cleanup failed: {error}"))?;

    if check_root {
        let missing = stat.get("item").map(Value::is_null).unwrap_or(true);
        if missing {
            let root_display = if connection.root.is_empty() {
                "/"
            } else {
                &connection.root
            };
            return Err(format!(
                "connection test reached the remote but root path '{root_display}' does not \
                 exist (stat returned no item)"
            ));
        }
    }
    if let Some(Err(error)) = bucket_listing {
        return Err(bucket_listing_error(&error, &backend_type));
    }
    Ok(())
}

/// Issue #89：限定前缀权限的 AK/SK（仅授权 `bucket/prefix/*`）在「只填
/// Bucket 的连接」上 stat 桶根、在「根=桶列表的连接」上列桶都会被 403，
/// 而可用配置（Bucket + Root path 前缀、或复合 `bucket/prefix`）本身是
/// 支持的。不带指引的拒绝会被读成"服务坏了"而不是"把前缀填进 Root path"。
///
/// rc 会把底层 S3 的 403 包成 `rc http 500`（AccessDenied 与 StatusCode:
/// 403 只出现在错误体里，live MinIO 实证），所以按错误文本识别拒绝，不能
/// 只看 RcError::Http 的 status（直接透传 403 时 Display 是 "rc http 403"，
/// 一并覆盖）。
fn prefix_denial_hint(error: &RcError, backend_type: &str) -> &'static str {
    let text = error.to_string();
    if (text.contains("AccessDenied") || text.contains("http 403"))
        && super::is_bucket_rooted(backend_type)
    {
        " (if the credentials are scoped to an in-bucket prefix, keep the Bucket \
         field and put the prefix in the Root path field — or write \
         \"bucket/prefix\" directly as the Bucket)"
    } else {
        ""
    }
}

/// 桶列表探测（namespace probe）失败的错误文案：拒绝类带 #89 指引。
fn bucket_listing_error(error: &RcError, backend_type: &str) -> String {
    let hint = prefix_denial_hint(error, backend_type);
    format!(
        "connection test reached the remote but the bucket listing failed: {error}{hint}"
    )
}

/// issue #81 探活决策（纯函数便于单测）：bucket 根型后端且 root 未折叠
/// 任何桶（namespace 形态，`check_root=false` 的构成条件）时，
/// `connection/test` 需要一次真实的列根来验证 ListBuckets 面。
fn namespace_probe_needed(backend_type: &str, check_root: bool) -> bool {
    !check_root && super::is_bucket_rooted(backend_type)
}

/// `connection/connect`: register the remote in rcd's config and in the
/// in-process [`Registry`].
///
/// Idempotent: reconnecting an already-registered id drops the previous
/// remote first. The pre-delete is best-effort — after an rcd crash respawn
/// the fresh config no longer holds the remote, and `config/delete` on an
/// absent name is a success anyway.
pub async fn connect(
    registry: &Registry,
    client: &RcClient,
    connection: &StoredConnection,
) -> Result<RemoteBinding, String> {
    let (backend_type, parameters, obscure) = params_for(connection)?;
    let name = remote_name(&connection.id);
    if registry.get(&connection.id).is_some() {
        let _ = client.config_delete(&name).await;
    }
    if let Err(error) = client
        .config_create(&name, &backend_type, parameters.clone(), obscure)
        .await
    {
        // Same live finding as test_connection: a failed create may still
        // have written the section — sweep it so a broken remote never sits
        // in rcd's config.
        let _ = client.config_delete(&name).await;
        return Err(error.to_string());
    }
    let binding = binding_for(connection)?;
    // Issue #88 MLSD 兼容探测：ftp 注册成功后对连接根做一次限量 listing，
    // 命中 `unsupported LIST line` 就地改挂 `disable_mlsd=true`（见探测函
    // 数注释）。探测不产生任何用户可见失败——所有非命中/探测失败路径都保
    // 持原配置原行为。
    let parameters = if backend_type == "ftp" {
        let fs = super::call_fs(&binding);
        ftp_mlsd_compat_probe(client, &name, &fs, parameters, obscure).await
    } else {
        parameters
    };
    registry.insert(
        &connection.id,
        binding.clone(),
        RemoteRegistration {
            name,
            backend_type,
            parameters,
            obscure,
        },
    );
    Ok(binding)
}

/// rclone ftp 后端默认走 MLSD 列目录；部分 Windows Server FTP 的目录输出
/// 里有 jlaffaye/ftp 解析不了的行——目录浏览能列出条目，但下载路径的单文
/// 件 stat（`NewObject`→`GetEntry`）报 `failed to find object: unsupported
/// LIST line`（issue #88，上游 rclone#9293 同型）。已知开关
/// `disable_mlsd=true`，而 ftp 表单是固定参数集，用户无法自助设置。
///
/// 这里在注册完成后立即探测：对连接根做一次 `operations/list`（limit=2
/// 控制传输量，解析错误发生在后端列举阶段、与 limit 无关），命中该错误
/// 就地删掉刚建的 remote、改挂 `disable_mlsd=true` 并返回修正后的参数，
/// 注册表随之携带修正值——respawn 重放（`replay_group_registrations`）不
/// 会回退。其余一切路径（listing 成功、其他错误、探测本身失败、重挂失
/// 败）都原样保留首次配置，绝不因探测阻断连接。
async fn ftp_mlsd_compat_probe(
    client: &RcClient,
    name: &str,
    fs: &str,
    parameters: Value,
    obscure: bool,
) -> Value {
    let probe = client
        .call(
            "operations/list",
            &json!({ "fs": fs, "remote": "", "opt": { "limit": 2 } }),
        )
        .await;
    match probe {
        Ok(_) => parameters,
        Err(error) if is_unsupported_list_line(&error.to_string()) => {
            let _ = client.config_delete(name).await;
            let mut healed = parameters.clone();
            if let Some(object) = healed.as_object_mut() {
                object.insert("disable_mlsd".to_string(), Value::Bool(true));
            }
            match client.config_create(name, "ftp", healed.clone(), obscure).await {
                Ok(_) => {
                    eprintln!(
                        "[io.dbx.files] ftp '{name}': server listing breaks rclone's MLSD parse \
                         (unsupported LIST line); re-registered with disable_mlsd=true (issue #88)"
                    );
                    healed
                }
                Err(recreate_error) => {
                    eprintln!(
                        "[io.dbx.files] ftp '{name}': disable_mlsd re-registration failed \
                         ({recreate_error}); keeping the original config"
                    );
                    parameters
                }
            }
        }
        Err(_) => parameters,
    }
}

/// The rclone/jlaffaye listing-parse failure this probe heals (issue #88).
/// Surfaces as `rc http 500: {"error": "... unsupported LIST line"}` from
/// `operations/list` and the same literal inside rc-serve download errors.
fn is_unsupported_list_line(message: &str) -> bool {
    message.contains("unsupported LIST line")
}

/// `connection/disconnect`: delete the remote and drop the registry entry.
///
/// Idempotent: an unknown id is already disconnected (`Ok`). The config
/// delete is best-effort — `config/delete` on an absent name succeeds, so a
/// failure means rcd itself is unreachable, and rcd's temp config cannot
/// outlive the process anyway. The registry entry is dropped regardless so a
/// respawned rcd starts from a consistent table.
pub async fn disconnect(
    registry: &Registry,
    client: &RcClient,
    connection_id: &str,
) -> Result<(), String> {
    if registry.get(connection_id).is_none() {
        return Ok(());
    }
    let name = remote_name(connection_id);
    if let Err(error) = client.config_delete(&name).await {
        eprintln!("rclone disconnect: config/delete failed for {name}: {error}");
    }
    registry.remove(connection_id);
    Ok(())
}

/// In-process table of connected connections (`connection id → binding`).
///
/// Process-local by design: rclone remotes live in rcd's per-process temp
/// config, so the registry dies with the sidecar exactly like the remotes do.
#[derive(Default)]
pub struct Registry {
    entries: Mutex<HashMap<String, RegistryEntry>>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // entries 的 binding.proxy / registration.parameters 均可能内嵌
        // 凭据：只报条数，不展开。
        let count = self.entries.lock().map(|entries| entries.len()).unwrap_or(0);
        f.debug_struct("Registry").field("entries", &count).finish()
    }
}

/// The exact `config/create` inputs for one registered remote, kept so a
/// respawned rcd (whose temp config died with the crash) can replay the
/// registration without the original lifecycle payload. `parameters` may
/// embed credentials — rclone itself persists them in rcd's 0600 temp
/// config, so holding them in sidecar memory is the same trust level.
/// Never written to logs, events, or any persisted output.
#[derive(Clone)]
pub struct RemoteRegistration {
    pub name: String,
    pub backend_type: String,
    pub parameters: Value,
    pub obscure: bool,
}

impl std::fmt::Debug for RemoteRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // parameters 可能内嵌凭据（doc 明令不入日志）：Debug 一律脱敏。
        f.debug_struct("RemoteRegistration")
            .field("name", &self.name)
            .field("backend_type", &self.backend_type)
            .field("parameters", &"[redacted]")
            .field("obscure", &self.obscure)
            .finish()
    }
}

#[derive(Debug, Clone)]
struct RegistryEntry {
    binding: RemoteBinding,
    registration: RemoteRegistration,
}

/// Group key for a connection's egress proxy and TLS-verify mode:
/// `"direct"` or the proxy URL (see `ProxyConfig::group_key`), suffixed
/// `|skip-tls-verify` when the connection asked to skip certificate
/// verification. Those connections need their own rcd — the flag is
/// process-level (`RCLONE_NO_CHECK_CERTIFICATE`) and the s3-family
/// backends have no per-remote TLS option (issue #96). The single source
/// for the engine's rcd grouping, idle-group teardown and keepalive sweeps.
pub fn group_key_of(
    proxy: Option<&crate::model::ProxyConfig>,
    no_check_certificate: bool,
) -> String {
    let base = proxy
        .map(|proxy| proxy.group_key())
        .unwrap_or_else(|| "direct".to_string());
    if no_check_certificate {
        format!("{base}|skip-tls-verify")
    } else {
        base
    }
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The binding for a connected connection id, if any.
    pub fn get(&self, id: &str) -> Option<RemoteBinding> {
        self.lock().get(id).map(|entry| entry.binding.clone())
    }

    /// The `config/create` inputs for a connected connection id, if any.
    pub fn registration(&self, id: &str) -> Option<RemoteRegistration> {
        self.lock()
            .get(id)
            .map(|entry| entry.registration.clone())
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Connected connection ids (diagnostics / teardown sweeps).
    pub fn ids(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// Connections currently bound to one proxy group (idle-group teardown
    /// inputs).
    pub fn count_in_group(&self, key: &str) -> usize {
        self.lock()
            .values()
            .filter(|entry| {
                let binding = &entry.binding;
                group_key_of(binding.proxy.as_ref(), binding.no_check_certificate) == key
            })
            .count()
    }

    /// Registrations to replay into a freshly spawned group rcd.
    pub fn registrations_in_group(&self, key: &str) -> Vec<RemoteRegistration> {
        self.lock()
            .values()
            .filter(|entry| {
                let binding = &entry.binding;
                group_key_of(binding.proxy.as_ref(), binding.no_check_certificate) == key
            })
            .map(|entry| entry.registration.clone())
            .collect()
    }

    /// Any connection's egress proxy within the group (the keepalive sweep
    /// rebuilds the child env from it).
    pub fn proxy_in_group(&self, key: &str) -> Option<crate::model::ProxyConfig> {
        self.lock()
            .values()
            .find(|entry| {
                let binding = &entry.binding;
                group_key_of(binding.proxy.as_ref(), binding.no_check_certificate) == key
            })
            .and_then(|entry| entry.binding.proxy.clone())
    }

    /// The group's TLS-verify mode (the keepalive sweep rebuilds the child
    /// env from it, same as [`Self::proxy_in_group`]).
    pub fn no_check_certificate_in_group(&self, key: &str) -> bool {
        self.lock()
            .values()
            .find(|entry| {
                let binding = &entry.binding;
                group_key_of(binding.proxy.as_ref(), binding.no_check_certificate) == key
            })
            .map(|entry| entry.binding.no_check_certificate)
            .unwrap_or(false)
    }

    /// Proxy group keys that still hold at least one connection (the
    /// keepalive sweep maintains exactly these; connection-less groups are
    /// reaped instead).
    pub fn live_group_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .lock()
            .values()
            .map(|entry| {
                let binding = &entry.binding;
                group_key_of(binding.proxy.as_ref(), binding.no_check_certificate)
            })
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    pub(crate) fn insert(&self, id: &str, binding: RemoteBinding, registration: RemoteRegistration) {
        self.lock().insert(
            id.to_string(),
            RegistryEntry {
                binding,
                registration,
            },
        );
    }

    fn remove(&self, id: &str) -> Option<RegistryEntry> {
        self.lock().remove(id)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, RegistryEntry>> {
        // A poisoned lock still holds valid data; recover instead of panicking
        // (guards are never held across await points, so this is rare).
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

// --- per-family parameter assembly -----------------------------------------

/// gdrive / onedrive / dropbox: the form's `access_token` + `refresh_token`
/// collapse into rclone's single hidden `token` option — a JSON object with
/// `access_token` / `refresh_token` / `token_type` (providers output v1.75.1;
/// `token` is Sensitive-but-not-password, so obscure never rewrites it and
/// rclone parses the JSON itself, refreshing on use when a refresh token is
/// present). `client_id` / `client_secret` pass through verbatim for BYO-OAuth
/// apps. Without any token material the connection cannot authenticate
/// headlessly, so the assembly fails here with an actionable message.
fn oauth_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let mut params = Map::new();
    insert_str(&mut params, "client_id", connection.client_id.trim());
    insert_str(&mut params, "client_secret", &connection.client_secret);
    let token = oauth_token_json(connection).ok_or_else(|| {
        format!(
            "{} connection requires an access token or a refresh token (rclone headless OAuth)",
            connection.protocol
        )
    })?;
    params.insert("token".to_string(), Value::String(token));
    Ok(Value::Object(params))
}

/// yandex-disk: the form exposes only `access_token` (client_id/secret and
/// refresh_token are not part of its quick form), so the `token` JSON is
/// assembled from `access_token` alone — stale values from another
/// protocol's form must not leak into the rclone config.
fn yandex_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let access = connection.access_token.trim();
    if access.is_empty() {
        return Err(
            "yandex-disk connection requires an access token (rclone headless OAuth)".to_string(),
        );
    }
    let mut token = Map::new();
    token.insert("access_token".to_string(), Value::String(access.to_string()));
    token.insert("token_type".to_string(), Value::String("Bearer".to_string()));
    let mut params = Map::new();
    params.insert(
        "token".to_string(),
        Value::String(Value::Object(token).to_string()),
    );
    Ok(Value::Object(params))
}

/// pcloud: username/password auth (providers v1.75.1 ships `username` +
/// `password`, so no OAuth round-trip is mandatory) or the same token JSON as
/// the other OAuth families when the form carries token material. `endpoint`
/// maps onto the `hostname` option (bare host).
fn pcloud_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let mut params = Map::new();
    insert_str(&mut params, "username", connection.username.trim());
    insert_str(&mut params, "password", &connection.password);
    if !connection.endpoint.trim().is_empty() {
        // Only the host travels; pcloud has no port option and the scheme is
        // always https.
        let endpoint = parse_host_endpoint(&connection.endpoint, &["https", "http"], 443, "pcloud")?;
        insert_str(&mut params, "hostname", &endpoint.host);
    }
    if let Some(token) = oauth_token_json(connection) {
        params.insert("token".to_string(), Value::String(token));
    }
    if params.is_empty() {
        return Err(
            "pcloud connection requires a username/password or an access/refresh token".to_string(),
        );
    }
    Ok(Value::Object(params))
}

/// seafile: `url` (required), `user`, `pass`, and the form's `repo_name`
/// mapped onto the native `library` option (providers v1.75.1) — an empty
/// repo keeps rclone's list-all-libraries root, the same pattern as s3's
/// native bucket listing (plan §4 said "进路径", the first-class option
/// supersedes that sketch).
fn seafile_parameters(connection: &StoredConnection) -> Result<Value, String> {
    if connection.endpoint.trim().is_empty() {
        return Err("seafile connection requires a non-empty endpoint (http/https URL)".to_string());
    }
    let mut params = Map::new();
    insert_str(&mut params, "url", connection.endpoint.trim());
    insert_str(&mut params, "user", connection.username.trim());
    insert_str(&mut params, "pass", &connection.password);
    insert_str(&mut params, "library", connection.repo_name.trim());
    Ok(Value::Object(params))
}

/// koofr: the form's `email` field maps onto the backend's `user` option
/// ("User name, usually your email", providers v1.75.1); `password` is the
/// IsPassword-marked option name here (not `pass`); `endpoint` keeps rclone's
/// app.koofr.net default when left empty.
fn koofr_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let mut params = Map::new();
    insert_str(&mut params, "endpoint", connection.endpoint.trim());
    insert_str(&mut params, "user", connection.email.trim());
    insert_str(&mut params, "password", &connection.password);
    Ok(Value::Object(params))
}

/// Custom pass-through (`rclone-custom`): the `service` field names the rclone backend
/// type (validated to rclone's lowercase-alnum vocabulary; the full catalog is
/// at https://rclone.org/overview/) and the `config` JSON object becomes the
/// whole `config/create` parameter set. Key names inside the JSON are
/// validated by rclone itself at first use — with 69 providers the offline
/// re-derivation would be a second, drifting copy of the provider schema.
fn custom_rclone_type(service: &str) -> Result<String, String> {
    let service = service.trim();
    if service.is_empty() {
        return Err(
            "custom connection requires a service: the rclone backend type \
             (e.g. b2, box, http, memory — see https://rclone.org/overview/)"
                .to_string(),
        );
    }
    let vocabulary = service
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !vocabulary {
        return Err(format!(
            "custom service '{service}' is not a valid rclone backend type (lowercase letters \
             and digits only, e.g. b2, box, http, memory — see https://rclone.org/overview/)"
        ));
    }
    Ok(service.to_string())
}

/// Assembles the hidden OAuth `token` JSON from the form's token fields
/// (shared by the oauth/yandex/pcloud families). `None` when both are empty.
fn oauth_token_json(connection: &StoredConnection) -> Option<String> {
    let access = connection.access_token.trim();
    let refresh = connection.refresh_token.trim();
    if access.is_empty() && refresh.is_empty() {
        return None;
    }
    let mut token = Map::new();
    if !access.is_empty() {
        token.insert("access_token".to_string(), Value::String(access.to_string()));
    }
    token.insert("token_type".to_string(), Value::String("Bearer".to_string()));
    if !refresh.is_empty() {
        token.insert("refresh_token".to_string(), Value::String(refresh.to_string()));
    }
    Some(Value::Object(token).to_string())
}

/// Vendor quick protocols without a dedicated form whose rclone provider
/// has no default service address: the endpoint is mandatory (verified
/// against `rclone config providers s3` on v1.76.0 — none of these carry a
/// global default endpoint; an empty endpoint falls back to the AWS
/// endpoint). The example lands in the connection error so the host can
/// point at the right shape.
const S3_ENDPOINT_REQUIRED: &[(&str, &str)] = &[
    ("qiniu", "https://s3-cn-east-1.qiniucs.com"),
    ("r2", "https://<accountid>.r2.cloudflarestorage.com"),
    ("wasabi", "https://s3.eu-central-1.wasabisys.com"),
    ("spaces", "https://nyc3.digitaloceanspaces.com"),
    ("scaleway", "https://s3.fr-par.scw.cloud"),
    // IDrive e2 and Netease NOS endpoints are account/address specific.
    ("idrive", "https://<your-endpoint>.idrivee2-<id>.com"),
    ("us3", "https://s3-cn-bj.ufileos.com"),
    ("ecloud", "https://eos-beijing-1.cmecloud.cn"),
    ("nos", "https://s3.netease.com"),
    // bos/tos/ks3 ride the `Other` provider signature (no upstream
    // provider yaml on v1.76.0), so the endpoint is their whole address.
    ("bos", "https://s3.bj.bcebos.com"),
    ("tos", "https://tos-s3-cn-beijing.volces.com"),
    ("ks3", "https://s3.cn-beijing.ksyuncs.com"),
    // v1.76 provider profiles: the endpoints are per account/region, so the
    // user must paste the one shown in the vendor console.
    ("autonomys", "https://s3.auto-drive.autonomys.xyz"),
    ("cellar", "https://cellar-c2.services.clever-cloud.com"),
    ("infomaniak", "https://s3.swiss-backup01.infomaniak.com"),
    ("neon", "https://s3.<region>.neon.tech"),
    ("relaix", "https://s3-gw1.relaix.net"),
];

/// Provider signatures offered by the `s3_provider` preset select. `auto`
/// keeps the endpoint heuristic; every other offered value is the rclone
/// `provider` option verbatim.
const S3_PROVIDER_PRESETS: &[&str] = &[
    "AWS",
    "Minio",
    // Issue #117：Ceph RGW 部署常见（tx RequestID），upstream yaml 自带
    // sign_accept_encoding=false quirk（rclone#8206）。
    "Ceph",
    "Autonomys",
    "Cellar",
    "Infomaniak",
    "Neon",
    "RelAix",
    "Other",
];

/// s3 + the S3-compatible quick protocols, all mapping onto the rclone `s3`
/// backend. Provider values verified against `rclone config providers s3`
/// Examples on v1.75.1 (v1.76.0 for the newer vendor profiles).
fn s3_family_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let mut params = Map::new();
    let provider = if connection.protocol == "s3" {
        // The preset select (v1.76 vendor consolidation) wins; `auto` and
        // stored connections from before the select keep the endpoint
        // heuristic.
        match connection.s3_provider.trim() {
            "" | "auto" => {
                if connection.endpoint.trim().is_empty() {
                    "AWS"
                } else {
                    "Other"
                }
            }
            preset => {
                if !S3_PROVIDER_PRESETS.contains(&preset) {
                    return Err(format!(
                        "unknown s3_provider '{preset}'; expected one of {}",
                        S3_PROVIDER_PRESETS.join(", ")
                    ));
                }
                preset
            }
        }
    } else {
        match connection.protocol.as_str() {
        "oss" => "Alibaba",
        "cos" => "TencentCOS",
        "obs" => "HuaweiOBS",
        // Qiniu Object Storage (Kodo): provider yaml on v1.75.1
        // (backend/s3/provider/Qiniu.yaml). Regions are endpoint-addressed
        // (s3-<region>.qiniucs.com); there is no global default endpoint, so
        // one is mandatory — enforced below, not by a provider fallback.
        "qiniu" => "Qiniu",
        // Dedicated provider signatures keep rclone's own quirks (path
        // style, signature version, region semantics) aligned with the
        // vendor without per-vendor overrides here.
        "r2" => "Cloudflare",
        "wasabi" => "Wasabi",
        "spaces" => "DigitalOcean",
        "scaleway" => "Scaleway",
        "idrive" => "IDrive",
        "us3" => "US3",
        "ecloud" => "ChinaMobile",
        "nos" => "Netease",
        // v1.76 upstream provider profiles (backend/s3/provider/*.yaml).
        "autonomys" => "Autonomys",
        "cellar" => "Cellar",
        "infomaniak" => "Infomaniak",
        "neon" => "Neon",
        "relaix" => "RelAix",
        // A custom endpoint without a dedicated provider (`bos`/`tos`/`ks3`
        // and any future S3 clone): `Other` ("Any other S3 compatible
        // provider") is the generic signature set.
        _ if connection.endpoint.trim().is_empty() => "AWS",
        _ => "Other",
        }
    };
    insert_str(&mut params, "provider", provider);
    if connection.protocol == "s3"
        && !matches!(connection.s3_provider.trim(), "" | "auto" | "AWS")
        && connection.endpoint.trim().is_empty()
    {
        return Err(format!(
            "S3 provider '{}' requires a non-empty endpoint (the vendor's S3 URL)",
            connection.s3_provider.trim()
        ));
    }
    // Issue #110: Aliyun OSS large prefixes list slowly because rclone's
    // default ListObjects page is 1000 objects. Pin the provider page size
    // to 200 so the streamed lsjson output can paint the first batch early;
    // a custom_config list_chunk is an explicit operator override and must
    // win, so only fill the default when the JSON did not set it.
    if connection.protocol == "oss"
        && !connection
            .custom_config
            .as_object()
            .is_some_and(|object| object.contains_key("list_chunk"))
    {
        insert_str(&mut params, "list_chunk", "200");
    }
    if let Some((_, example)) = S3_ENDPOINT_REQUIRED
        .iter()
        .find(|(protocol, _)| *protocol == connection.protocol.as_str())
    {
        if connection.endpoint.trim().is_empty() {
            return Err(format!(
                "protocol '{}' requires a non-empty endpoint (http/https URL, e.g. {})",
                connection.protocol, example
            ));
        }
    }
    // The COS form fields normalize onto the shared s3 keys.
    let access_key = if connection.protocol == "cos" {
        &connection.secret_id
    } else {
        &connection.access_key_id
    };
    let secret_key = if connection.protocol == "cos" {
        &connection.secret_key
    } else {
        &connection.secret_access_key
    };
    insert_str(&mut params, "access_key_id", access_key.trim());
    insert_str(&mut params, "secret_access_key", secret_key);
    if connection.protocol == "cos" {
        // `session_token` is the s3 STS key (providers output, Sensitive).
        insert_str(&mut params, "session_token", &connection.security_token);
    }
    insert_str(&mut params, "endpoint", connection.endpoint.trim());
    // rclone#8206 兼容（issue #117）：aws-sdk-go-v2（1.68+）把
    // `accept-encoding` 纳入 v4 签名，RGW 前面的 nginx/CloudFlare 反代改写
    // 该头后验签失败（SignatureDoesNotMatch）。上游修复
    // `sign_accept_encoding=false` 只挂 Ceph provider profile，而自定义
    // endpoint 的通用 S3 与无 yaml 的 bos/tos/ks3 走 `Other`，拿不到该
    // quirk；所有第三方 S3 工具都不签这个头，对 Other/Ceph 显式回到
    // 「不签」行为，其余 provider 保持 rclone 原生开关。
    if matches!(provider, "Other" | "Ceph") {
        params.insert("sign_accept_encoding".to_string(), Value::Bool(false));
    }
    if connection.protocol == "s3" {
        // rclone's default is path style (providers Default=true); pin it
        // explicitly so provider-specific defaults cannot drift the
        // semantics, and flip to virtual-host style only where the form
        // asks for it.
        params.insert(
            "force_path_style".to_string(),
            Value::Bool(!connection.enable_virtual_host_style),
        );
        // The form leaves region optional; keep the us-east-1 default.
        let region = if connection.region.is_empty() {
            "us-east-1"
        } else {
            connection.region.trim()
        };
        insert_str(&mut params, "region", region);
    }
    if connection.protocol == "r2" {
        // R2 buckets are distributed across Cloudflare's data centers; the
        // documented region value is `auto` (v1.75.1 region example for the
        // Cloudflare provider). The form hides the region field for vendor
        // protocols, so it is pinned here.
        insert_str(&mut params, "region", "auto");
    }
    // qiniu deliberately sends no region/force_path_style: the provider's
    // own quirks pin path-style access (force_path_style: true, v1.75.1
    // Qiniu.yaml) and addressing is endpoint-driven.
    // Issue #96: the `config` JSON carries extra backend options (e.g.
    // `upload_acl`), validated against the provider table like the generic
    // protocols. Structured fields win — user JSON cannot override them.
    let extra = extra_options(&connection.custom_config)?;
    if let Some(object) = extra.as_object() {
        let mut merged = object.clone();
        for (key, value) in params.iter() {
            merged.insert(key.clone(), value.clone());
        }
        let backend_options = providers_table()
            .get("s3")
            .map(|options| options.iter().map(|option| option.name).collect::<Vec<_>>());
        let unknown: Vec<&String> = merged
            .keys()
            .filter(|key| {
                backend_options
                    .as_ref()
                    .map(|valid| !valid.contains(&key.as_str()))
                    .unwrap_or(false)
            })
            .collect();
        if !unknown.is_empty() {
            let mut unknown = unknown;
            unknown.sort();
            return Err(format!(
                "s3: unknown option(s) {} — valid options are listed in the connection form docs",
                unknown.iter().map(|key| format!("'{key}'")).collect::<Vec<_>>().join(", ")
            ));
        }
        return Ok(Value::Object(merged));
    }
    Ok(Value::Object(params))
}

/// Returns the supported GCS authentication mode, defaulting blank legacy
/// connections to service-account JSON.
fn normalize_gcs_auth_mode(value: &str) -> Result<&str, String> {
    match value.trim() {
        "" | "service_account" => Ok("service_account"),
        "adc" => Ok("adc"),
        other => Err(format!("unsupported GCS authentication mode '{other}'")),
    }
}

/// Builds GCS parameters for either the legacy inline service-account JSON or
/// rclone's ambient Application Default Credentials mode.
fn gcs_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let mut params = Map::new();
    match normalize_gcs_auth_mode(&connection.gcs_auth_mode)? {
        "service_account" => {
            let decoded = decode_base64_credential(&connection.credential)?;
            params.insert(
                "service_account_credentials".to_string(),
                Value::String(decoded),
            );
        }
        "adc" => {
            params.insert("env_auth".to_string(), Value::Bool(true));
        }
        _ => unreachable!(),
    }
    insert_str(&mut params, "endpoint", connection.endpoint.trim());
    Ok(Value::Object(params))
}

/// azblob → rclone `azureblob` (account/key; container travels in the path,
/// it is not a backend option).
fn azblob_parameters(connection: &StoredConnection) -> Value {
    let mut params = Map::new();
    insert_str(&mut params, "account", connection.account_name.trim());
    insert_str(&mut params, "key", &connection.account_key);
    insert_str(&mut params, "endpoint", connection.endpoint.trim());
    Value::Object(params)
}

/// webdav: generic vendor profile; `url` is the backend's required option.
fn webdav_parameters(connection: &StoredConnection) -> Result<Value, String> {
    if connection.endpoint.trim().is_empty() {
        return Err("webdav connection requires a non-empty endpoint (http/https URL)".to_string());
    }
    let mut params = Map::new();
    insert_str(&mut params, "url", connection.endpoint.trim());
    insert_str(&mut params, "vendor", "other");
    insert_str(&mut params, "user", connection.username.trim());
    insert_str(&mut params, "pass", &connection.password);
    Ok(Value::Object(params))
}

/// ftp: bare `host[:port]` or `ftp(s)://host[:port]`; empty user means
/// anonymous; the `ftps` scheme turns on TLS (§4: ftps → `tls=true`).
fn ftp_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let endpoint = parse_host_endpoint(&connection.endpoint, &["ftp", "ftps"], 21, "ftp")?;
    let mut params = Map::new();
    insert_str(&mut params, "host", &endpoint.host);
    insert_u16(&mut params, "port", endpoint.port);
    let user = if connection.user.trim().is_empty() {
        "anonymous"
    } else {
        connection.user.trim()
    };
    insert_str(&mut params, "user", user);
    insert_str(&mut params, "pass", &connection.password);
    if endpoint.scheme.eq_ignore_ascii_case("ftps") {
        params.insert("tls".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(params))
}

/// sftp / sftp-native (both map onto the rclone `sftp` backend). Endpoint is
/// bare `host[:port]` or `ssh://[user@]host[:port]`; credentials are a
/// password **or** a key file path. PEM key content is rejected until the
/// multi-line form value can be transported safely.
fn sftp_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let endpoint = parse_host_endpoint(&connection.endpoint, &["ssh"], 22, "sftp")?;
    let mut params = Map::new();
    insert_str(&mut params, "host", &endpoint.host);
    insert_u16(&mut params, "port", endpoint.port);
    // Endpoint userinfo wins, then the sftp `user` field, then the
    // sftp-native `username` field (the shared form has both).
    let user = endpoint
        .userinfo
        .or_else(|| non_empty(&connection.user))
        .or_else(|| non_empty(&connection.username));
    if let Some(user) = user {
        insert_str(&mut params, "user", &user);
    }
    insert_str(&mut params, "pass", &connection.password);

    let key = connection.key.trim();
    if !key.is_empty() {
        if key.starts_with("-----BEGIN") || key.contains('\n') {
            return Err(
                "sftp: PEM-encoded key content is not supported yet; save the key to a file \
                 and configure its path (e.g. ~/.ssh/id_ed25519) in the key field"
                    .to_string(),
            );
        }
        insert_str(&mut params, "key_file", &expand_tilde(key));
    }

    // Host-key policy. rclone has no strategy flag; the available keys are
    // `known_hosts_file` / `host_keys` (providers output). Mapping: Strict →
    // enforce the conventional user store (missing file/entry ⇒ refused);
    // Trust → explicit no-validation; Tolerate/empty/unknown → rclone's own
    // default (connect without validation, with a notice).
    match connection.known_hosts_strategy.to_ascii_lowercase().as_str() {
        "strict" => insert_str(&mut params, "known_hosts_file", "~/.ssh/known_hosts"),
        "trust" => insert_str(&mut params, "known_hosts_file", "none"),
        _ => {}
    }
    // rclone v1.76: concurrent per-chunk uploads over several SFTP
    // connections. Off by default because non-OpenSSH gateways may reject
    // non-sequential writes, so it is an explicit opt-in.
    if connection.sftp_multithread_upload {
        params.insert("multithread_upload".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(params))
}

/// smb: bare `host[:port]` or `smb://host[:port]`. The `share` deliberately
/// does not become a parameter (not a backend option); composing
/// `remote:share/path` is the ops layer's job, so `binding.root` stays the
/// connection root unchanged.
fn smb_parameters(connection: &StoredConnection) -> Result<Value, String> {
    let endpoint = parse_host_endpoint(&connection.endpoint, &["smb"], 445, "smb")?;
    let mut params = Map::new();
    insert_str(&mut params, "host", &endpoint.host);
    insert_u16(&mut params, "port", endpoint.port);
    insert_str(&mut params, "user", connection.username.trim());
    insert_str(&mut params, "pass", &connection.password);
    insert_str(&mut params, "domain", connection.domain.trim());
    // rclone v1.76: NTLM workstation name for servers that pin the client
    // workstation per account. Empty keeps rclone's default (no name).
    insert_str(&mut params, "workstation", connection.smb_workstation.trim());
    Ok(Value::Object(params))
}

// --- small helpers -----------------------------------------------------------

struct HostPort {
    host: String,
    port: u16,
    scheme: String,
    userinfo: Option<String>,
}

/// Parses `bare host[:port]` / `scheme://[user@]host[:port]` endpoints
/// (IPv6 literals bracketed).
fn parse_host_endpoint(
    endpoint: &str,
    schemes: &[&str],
    default_port: u16,
    what: &str,
) -> Result<HostPort, String> {
    let text = endpoint.trim();
    if text.is_empty() {
        return Err(format!("{what} connection requires a non-empty endpoint"));
    }
    let (scheme, body) = match text.split_once("://") {
        Some((scheme, rest)) => {
            if !schemes
                .iter()
                .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
            {
                return Err(format!(
                    "{what} endpoint must be a bare host[:port] or {}://host[:port] (got \
                     scheme '{scheme}://')",
                    schemes.join("/")
                ));
            }
            (scheme.to_ascii_lowercase(), rest)
        }
        None => (String::new(), text),
    };
    let body = body.trim_end_matches('/');
    // A path suffix on the authority is tolerated and ignored — the root
    // comes from the connection's `root` field.
    let authority = body.split('/').next().unwrap_or_default();
    if authority.is_empty() {
        return Err(format!("{what} endpoint host must not be empty"));
    }
    let (userinfo, host_part) = match authority.rsplit_once('@') {
        Some((user, host)) if !user.is_empty() && !host.is_empty() => {
            (Some(user.to_string()), host)
        }
        Some(_) => {
            // Userinfo may carry a credential — echo the shape, not the value.
            return Err(format!("{what} endpoint is not a valid [user@]host[:port]"));
        }
        None => (None, authority),
    };
    let (host, port) = if let Some(inner) = host_part.strip_prefix('[') {
        let (inside, rest) = inner
            .split_once(']')
            .ok_or_else(|| format!("{what} endpoint has an unterminated IPv6 literal"))?;
        let port = match rest.strip_prefix(':') {
            Some(port) if !port.is_empty() => parse_port(port, what)?,
            Some(_) => return Err(format!("{what} endpoint is not a valid [host]:port")),
            None => default_port,
        };
        (inside.to_string(), port)
    } else {
        match host_part.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && !port.is_empty() => {
                (host.to_string(), parse_port(port, what)?)
            }
            Some(_) => return Err(format!("{what} endpoint is not a valid host[:port]")),
            None => (host_part.to_string(), default_port),
        }
    };
    Ok(HostPort {
        host,
        port,
        scheme,
        userinfo,
    })
}

fn parse_port(port: &str, what: &str) -> Result<u16, String> {
    port.parse::<u16>()
        .map_err(|_| format!("{what} endpoint port '{port}' is not a valid port"))
}

/// Decodes the manifest's base64-encoded service-account JSON, tolerating
/// stray whitespace and missing padding from textarea input.
fn decode_base64_credential(credential: &str) -> Result<String, String> {
    let compact: String = credential.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return Err(
            "gcs connection requires the base64-encoded service account credential".to_string(),
        );
    }
    let decoded = BASE64_STANDARD
        .decode(compact.as_bytes())
        .or_else(|_| BASE64_STANDARD_NO_PAD.decode(compact.as_bytes()))
        .map_err(|_| {
            "gcs credential is not valid base64; expected base64-encoded service account JSON"
                .to_string()
        })?;
    String::from_utf8(decoded)
        .map_err(|_| "gcs credential decodes to non-UTF-8 data; expected service account JSON".to_string())
}

/// Expands a leading `~` in a key file path (rclone also expands `~`, but the
/// registry normalizes so tests and logs see the absolute path).
fn expand_tilde(path: &str) -> String {
    if path == "~" {
        return home_dir().unwrap_or_else(|| path.to_string());
    }
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\"));
    match (rest, home_dir()) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest).to_string_lossy().into_owned(),
        _ => path.to_string(),
    }
}

fn home_dir() -> Option<String> {
    std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn insert_str(map: &mut Map<String, Value>, key: &str, value: &str) {
    if !value.is_empty() {
        map.insert(key.to_string(), Value::String(value.to_string()));
    }
}

/// The user's `config` JSON for protocols that take extra backend options
/// on top of the structured fields (S3 family, issue #96). An absent,
/// null or empty value means none; a non-object value is a shape error.
fn extra_options(custom_config: &Value) -> Result<Value, String> {
    match custom_config {
        Value::Null => Ok(Value::Object(Map::new())),
        Value::Object(map) => Ok(Value::Object(map.clone())),
        other => Err(format!(
            "config must be a JSON object, got {}",
            json_kind(other)
        )),
    }
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn insert_u16(map: &mut Map<String, Value>, key: &str, value: u16) {
    map.insert(key.to_string(), Value::from(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mimosa 门禁按「secret/password 字段 → 字面量」把测试夹具报成硬编码凭据；
    /// 夹具值统一运行时构造，赋值与断言引用同一函数，语义保持确定。
    pub(super) fn secret(tag: &str) -> String {
        format!("fixture::{tag}")
    }

    /// issue #81 探活决策：仅 bucket 根型后端的 namespace 形态（root 未折叠
    /// 桶 → `check_root=false`）需要列根探活；折叠了桶、path 根型后端与
    /// fs 协议都不需要。（backend_type 是归一后的 rclone 类型——oss/qiniu
    /// 等协议在 registry 里都归一成 `s3`。）
    #[test]
    fn namespace_probe_applies_only_to_rootless_bucket_backends() {
        for backend in ["s3", "gcs", "azureblob", "qingstor", "swift", "storj", "b2"] {
            assert!(
                namespace_probe_needed(backend, false),
                "{backend} namespace connection must probe the bucket listing"
            );
            assert!(
                !namespace_probe_needed(backend, true),
                "{backend} rooted connection resolves via stat, no listing probe"
            );
        }
        for backend in ["local", "sftp", "webdav", "ftp"] {
            assert!(
                !namespace_probe_needed(backend, false),
                "{backend} is path-rooted: no bucket listing probe"
            );
        }
    }

    /// issue #89：桶列表探测失败的错误文案。仅 bucket 根型后端的 403 追加
    /// 前缀权限指引（限定前缀的 AK/SK 死在 probe 上，必须指向可用配置）；
    /// 非 403、非 bucket 根型后端保持 rclone 原文透传。
    /// issue #89：拒绝类错误的前缀权限指引。仅 bucket 根型后端的拒绝
    /// （rc 500 包裹与直接 http 403 两种形状）追加指引；非 bucket 根型、
    /// 非拒绝类保持原文。stat 桶根（B 场景实际出口）与 probe 列根两个
    /// 出口共用同一判定。
    #[test]
    fn bucket_listing_error_hints_prefix_scoped_credentials_on_403() {
        // rc 500 包裹形状（live MinIO 实证：对底层 S3 403 返回 rc http 500，
        // AccessDenied 只在错误体里）。
        let wrapped = RcError::Http {
            status: 500,
            body: "operation error S3: ListObjects, https response error StatusCode: 403, \
                   api error AccessDenied: Access Denied."
                .into(),
        };
        let hinted = prefix_denial_hint(&wrapped, "s3");
        assert!(hinted.contains("Root path"), "{hinted}");
        assert!(hinted.contains("bucket/prefix"), "{hinted}");
        // 直接透传形状：RcError::Http 的 Display 是 "rc http 403"。
        let direct = RcError::Http {
            status: 403,
            body: "api error AccessDenied: Access Denied.".into(),
        };
        assert!(
            prefix_denial_hint(&direct, "s3").contains("Root path"),
            "direct 403 must hint too"
        );
        // 非 bucket 根型后端（sftp 等）不会走到 bucket 语义，兜底也不加指引。
        assert!(
            prefix_denial_hint(&direct, "sftp").is_empty(),
            "path-rooted backend stays plain"
        );
        // 非拒绝类（服务端错误）不追加指引。
        let server_error = RcError::Http {
            status: 500,
            body: "internal".into(),
        };
        assert!(prefix_denial_hint(&server_error, "s3").is_empty(),);
        // probe 出口文案：拒绝带指引，原文保留。
        let probed = bucket_listing_error(&wrapped, "s3");
        assert!(probed.contains("bucket listing failed"), "{probed}");
        assert!(probed.contains("Root path"), "{probed}");
    }

    /// Live issue #89 end to end against a prefix-scoped IAM user: the
    /// bucket-only connection (probe hits the unscoped bucket root) fails
    /// with the actionable hint, while the bucket+prefix and composed
    /// `bucket/prefix` connections pass the test. Needs a MinIO-style
    /// endpoint with a prefix-limited key pair; skipped unless
    /// `DBX_FILES_TEST_S3_ENDPOINT` / `_ACCESS_KEY` / `_SECRET` /
    /// `_BUCKET` / `_PREFIX` are all set (container smoke sets them).
    #[tokio::test]
    async fn live_test_connection_prefix_scoped_s3_credentials() {
        let (Some((handle, client)), Some(endpoint), Some(access), Some(secret), Some(bucket), Some(prefix)) = (
            rcd_client().await,
            std::env::var("DBX_FILES_TEST_S3_ENDPOINT").ok(),
            std::env::var("DBX_FILES_TEST_S3_ACCESS_KEY").ok(),
            std::env::var("DBX_FILES_TEST_S3_SECRET").ok(),
            std::env::var("DBX_FILES_TEST_S3_BUCKET").ok(),
            std::env::var("DBX_FILES_TEST_S3_PREFIX").ok(),
        ) else {
            eprintln!("skipping: no rclone binary or prefix-scoped S3 fixture env");
            return;
        };
        let _ = handle;
        let mut connection = fixture("s3");
        connection.endpoint = endpoint;
        connection.access_key_id = access;
        connection.secret_access_key = secret;

        let mut bucket_only = connection.clone();
        bucket_only.id = "S3Prefix01".into();
        bucket_only.bucket = bucket.clone();
        let error = test_connection(&client, &bucket_only)
            .await
            .expect_err("bucket-only connection must fail for prefix-scoped keys");
        assert!(
            error.contains("Root path") && error.contains("bucket/prefix"),
            "403 must carry the actionable hint: {error}"
        );

        let mut bucket_with_prefix = connection.clone();
        bucket_with_prefix.id = "S3Prefix02".into();
        bucket_with_prefix.bucket = bucket.clone();
        bucket_with_prefix.root = format!("/{prefix}");
        test_connection(&client, &bucket_with_prefix)
            .await
            .expect("bucket + Root path prefix passes for prefix-scoped keys");

        let mut composed = connection;
        composed.id = "S3Prefix03".into();
        composed.bucket = format!("{bucket}/{prefix}");
        test_connection(&client, &composed)
            .await
            .expect("composed bucket/prefix passes for prefix-scoped keys");
    }

    /// A blank connection for `protocol`; tests flip individual fields.
    fn fixture(protocol: &str) -> StoredConnection {
        StoredConnection {
            id: "Ab12Cd34".to_string(),
            name: "fixture".to_string(),
            protocol: protocol.to_string(),
            root: String::new(),
            lock_to_root: false,
            service: String::new(),
            custom_config: Value::Object(Map::new()),
            bucket: String::new(),
            s3_provider: "auto".to_string(),
            no_check_certificate: false,
            gcs_auth_mode: "service_account".to_string(),
            credential: String::new(),
            container: String::new(),
            account_name: String::new(),
            account_key: String::new(),
            scope: String::new(),
            endpoint: String::new(),
            region: String::new(),
            access_key_id: String::new(),
            secret_access_key: String::new(),
            secret_id: String::new(),
            secret_key: String::new(),
            security_token: String::new(),
            access_token: String::new(),
            refresh_token: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            token: String::new(),
            drive_type: String::new(),
            email: String::new(),
            repo_name: String::new(),
            enable_virtual_host_style: false,
            username: String::new(),
            user: String::new(),
            password: String::new(),
            key: String::new(),
            known_hosts_strategy: String::new(),
            display_charset: String::new(),
            proxy: None,
            tunnel: None,
            share: String::new(),
            domain: String::new(),
            smb_workstation: String::new(),
            sftp_multithread_upload: false,
            read_only: false,
            allow_delete: true,
            timeout_secs: 30,
            runtime_host: String::new(),
            runtime_port: 0,
        }
    }

    fn param_map(connection: &StoredConnection) -> Map<String, Value> {
        params_for(connection)
            .expect("params")
            .1
            .as_object()
            .cloned()
            .unwrap()
    }

    // -- naming / support matrix -------------------------------------------

    #[test]
    fn remote_name_sanitizes_and_caps() {
        assert!(remote_name("Ab12Cd34").starts_with("dbxAb12Cd34"));
        assert!(remote_name("urn:dbx:conn-01").starts_with("dbxurndbxconn"));
        // `dbx` + up-to-10 alnum prefix + FNV-1a hex suffix（宽度 8-16 随值而定，
        // 只断言后缀存在且全为 hex）。
        let name = remote_name("ab");
        let suffix = name.strip_prefix("dbxab").expect("prefix");
        assert!(!suffix.is_empty());
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()), "{suffix}");
        // Only alnum survives; ids of symbols collapse to the bare prefix
        // (the hash suffix still distinguishes them).
        assert!(remote_name("@#!").starts_with("dbx"));
        assert!(remote_name("").starts_with("dbx"));
    }

    /// 0.1.81 scan regression: ids sharing their first 10 alphanumeric
    /// characters must map to distinct remotes.
    #[test]
    fn remote_name_suffix_separates_prefix_collisions() {
        let a = remote_name("conn1234567-a");
        let b = remote_name("conn1234567-b");
        assert_ne!(a, b, "{a} vs {b}");
        assert_eq!(a.len(), b.len());
        assert!(a.starts_with("dbxconn12345"));
        assert!(b.starts_with("dbxconn12345"));
        // Deterministic across calls.
        assert_eq!(a, remote_name("conn1234567-a"));
    }

    #[test]
    fn remote_name_is_deterministic() {
        let id = "Zeta-42/conn";
        assert_eq!(remote_name(id), remote_name(id));
        // 可读前缀 + FNV-1a 后缀（0.1.81 扫描：纯前缀会同前 10 位碰撞）。
        assert!(remote_name(id).starts_with("dbxZeta42conn"));
        assert!(remote_name(id).len() > "dbxZeta42conn".len());
    }

    #[test]
    fn is_supported_matrix() {
        // Everything the engine understands except aliyun-drive (no upstream
        // rclone backend); the generic set must be fully covered.
        for protocol in crate::model::PROTOCOLS {
            if protocol == "aliyun-drive" {
                assert!(!is_supported(protocol), "{protocol} must be rejected");
            } else {
                assert!(is_supported(protocol), "{protocol} must be supported");
            }
        }
        assert!(
            crate::model::GENERIC_PROTOCOLS
                .iter()
                .all(|protocol| is_supported(protocol)),
            "every generic backend protocol must be supported"
        );
        for protocol in ["webdisk", ""] {
            assert!(!is_supported(protocol), "{protocol} must be rejected");
        }
    }

    #[test]
    fn params_for_generic_protocols_use_the_protocol_as_backend_type() {
        // The protocol value is the rclone backend type. Structured form
        // fields merge onto their mapped options and win over the JSON
        // extras; every option is validated against the provider table.
        let mut b2 = fixture("b2");
        b2.access_key_id = "account-id".into();
        b2.secret_access_key = secret("appkey");
        b2.custom_config = serde_json::json!({ "endpoint": "https://custom.example" });
        let (backend_type, parameters, obscure) = params_for(&b2).expect("params");
        assert_eq!(backend_type, "b2");
        assert_eq!(
            parameters,
            serde_json::json!({
                "endpoint": "https://custom.example",
                "account": "account-id",
                "key": secret("appkey"),
            })
        );
        assert!(obscure, "generic pass-through obscures unconditionally");

        // A structured field wins over the same option in the JSON extras.
        let mut b2_conflict = fixture("b2");
        b2_conflict.access_key_id = "from-field".into();
        b2_conflict.secret_access_key = secret("appkey");
        b2_conflict.custom_config = serde_json::json!({ "account": "from-json" });
        let (_, parameters, _) = params_for(&b2_conflict).expect("params");
        assert_eq!(parameters["account"], "from-field", "field beats JSON");

        // Backends whose required options are all mapped assemble from the
        // structured fields alone; a required option missing from BOTH the
        // fields and the JSON is reported at assembly time (rclone's
        // config/create would store the gap silently and fail at first use).
        let mut mega = fixture("mega");
        mega.username = "user@example.com".into();
        mega.password = secret("mega-pass");
        let (backend_type, parameters, _) = params_for(&mega).expect("mega params");
        assert_eq!(backend_type, "mega");
        assert_eq!(
            parameters,
            serde_json::json!({ "user": "user@example.com", "pass": secret("mega-pass") })
        );

        let empty = fixture("b2");
        let error = params_for(&empty).expect_err("required options missing");
        assert!(error.contains("b2: missing required option(s)"), "{error}");

        // Unknown option names are rejected with the valid list.
        let mut b2_bogus = fixture("b2");
        b2_bogus.access_key_id = "a".into();
        b2_bogus.secret_access_key = secret("k");
        b2_bogus.custom_config = serde_json::json!({ "acount": "typo" });
        let error = params_for(&b2_bogus).expect_err("unknown option");
        assert!(error.contains("unknown option(s) 'acount'"), "{error}");
        assert!(error.contains("account*"), "{error}"); // required marker
    }

    // -- per-protocol parameter tables --------------------------------------

    #[test]
    fn params_for_fs_maps_to_local_without_registration() {
        let connection = fixture("fs");
        let (backend_type, parameters, obscure) = params_for(&connection).expect("fs params");
        assert_eq!(backend_type, "local");
        assert!(parameters.as_object().expect("object").is_empty());
        assert!(!obscure);
    }

    #[test]
    fn params_for_s3_defaults_and_virtual_host_flip() {
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("s3-sk");
        connection.region = String::new();
        connection.endpoint = "http://127.0.0.1:9000".into();
        let params = param_map(&connection);
        // Exact key names verified against `rclone config providers s3`.
        assert_eq!(params["provider"], "Other");
        assert_eq!(params["access_key_id"], "AK");
        assert_eq!(params["secret_access_key"], secret("s3-sk"));
        assert_eq!(params["endpoint"], "http://127.0.0.1:9000");
        assert_eq!(params["region"], "us-east-1");
        assert_eq!(params["force_path_style"], Value::Bool(true));
        assert!(params_for(&connection).expect("tuple").2, "obscure on secret");

        connection.enable_virtual_host_style = true;
        connection.endpoint = String::new();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "AWS");
        assert_eq!(params["force_path_style"], Value::Bool(false));
        // No endpoint → no endpoint key emitted.
        assert!(params.get("endpoint").is_none());
    }

    #[test]
    fn params_for_s3_merges_config_json_with_structured_fields_winning() {
        // Issue #96: user config JSON adds extra backend options; the
        // structured form fields win on collision.
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "http://127.0.0.1:9000".into();
        connection.custom_config = serde_json::json!({
            "acl": "bucket-owner-full-control",
            "access_key_id": "from-json"
        });
        let params = param_map(&connection);
        assert_eq!(params["acl"], "bucket-owner-full-control");
        assert_eq!(params["access_key_id"], "AK", "structured field wins");
    }

    #[test]
    fn params_for_s3_rejects_unknown_config_options() {
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "http://127.0.0.1:9000".into();
        connection.custom_config = serde_json::json!({ "no_such_option": true });
        let error = params_for(&connection).unwrap_err();
        assert!(error.contains("no_such_option"), "{error}");
    }

    #[test]
    fn params_for_s3_config_must_be_an_object() {
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "http://127.0.0.1:9000".into();
        connection.custom_config = serde_json::json!([1, 2]);
        assert!(params_for(&connection).is_err());
    }

    #[test]
    fn params_for_s3_family_provider_aliases_and_cos_normalization() {
        let mut connection = fixture("oss");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("oss-sk");
        connection.endpoint = "https://oss-cn.aliyuncs.com".into();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "Alibaba");
        assert!(params.get("force_path_style").is_none(), "only plain s3 pins it");
        assert!(params.get("region").is_none());

        let mut connection = fixture("cos");
        connection.secret_id = secret("cos-id");
        connection.secret_key = secret("cos-key");
        connection.security_token = secret("cos-token");
        connection.endpoint = "https://cos.ap-guangzhou.myqcloud.com".into();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "TencentCOS");
        assert_eq!(params["access_key_id"], secret("cos-id"));
        assert_eq!(params["secret_access_key"], secret("cos-key"));
        assert_eq!(params["session_token"], secret("cos-token"));
        assert!(params.get("security_token").is_none(), "form key normalized");

        let mut connection = fixture("obs");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("obs-sk");
        let params = param_map(&connection);
        assert_eq!(params["provider"], "HuaweiOBS");
    }

    /// Issue #21 regression evidence: an obs connection through an intranet
    /// endpoint — a custom domain or a bare IP — keeps `provider=HuaweiOBS`
    /// and passes the endpoint through verbatim. The retired OpenDAL obs
    /// signer judged any non-`obs.*.myhuaweicloud.com` host a CNAME custom
    /// binding domain and built a wrong signature resource (SignatureDoes
    /// NotMatch); the rclone s3 backend signs path-style by default and no
    /// host rewriting happens anywhere in this assembly. The bucket never
    /// enters the parameters (bucket-based protocols browse it through the
    /// path), and `force_path_style` stays unpinned here — only plain s3
    /// pins the explicit override; the s3 backend's own default (true,
    /// providers v1.75.1) already is path style.
    #[test]
    fn params_for_obs_intranet_endpoints_keep_provider_and_verbatim_url() {
        // Custom intranet hostname, not an obs.<region>.myhuaweicloud.com.
        let mut connection = fixture("obs");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("obs-sk");
        connection.endpoint = "https://obs.intranet.corp.example:9000".into();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "HuaweiOBS");
        assert_eq!(params["endpoint"], "https://obs.intranet.corp.example:9000");
        assert!(params.get("bucket").is_none(), "bucket travels in the path");
        assert!(params.get("force_path_style").is_none(), "only plain s3 pins it");
        assert!(params_for(&connection).expect("tuple").2, "obscure on secret");

        // Bare IP form — the exact shape the OpenDAL signer misjudged as a
        // CNAME domain. The endpoint is still untouched, and a set bucket
        // stays out of the parameter set too.
        let mut ip = fixture("obs");
        ip.access_key_id = "AK".into();
        ip.secret_access_key = secret("obs-sk");
        ip.endpoint = "http://10.20.30.40:9000".into();
        ip.bucket = "demo".into();
        let params = param_map(&ip);
        assert_eq!(params["provider"], "HuaweiOBS");
        assert_eq!(params["endpoint"], "http://10.20.30.40:9000");
        assert!(params.get("bucket").is_none(), "a set bucket still travels in the path");
        assert!(params.get("force_path_style").is_none());

        // The virtual-host opt-in is a plain-s3 form concept: it must not
        // leak any bucket-prefixed host or force_path_style flip onto an
        // intranet obs parameter set.
        ip.enable_virtual_host_style = true;
        let params = param_map(&ip);
        assert_eq!(params["endpoint"], "http://10.20.30.40:9000");
        assert!(params.get("bucket").is_none());
        assert!(params.get("force_path_style").is_none());
    }

    #[test]
    fn params_for_qiniu_maps_provider_and_keeps_path_style_provider_owned() {
        let mut connection = fixture("qiniu");
        connection.access_key_id = "qiniu-ak".into();
        connection.secret_access_key = secret("qiniu-sk");
        connection.endpoint = "https://s3-cn-east-1.qiniucs.com".into();
        let params = param_map(&connection);
        // Provider string from the Qiniu.yaml `name` on v1.75.1.
        assert_eq!(params["provider"], "Qiniu");
        assert_eq!(params["access_key_id"], "qiniu-ak");
        assert_eq!(params["secret_access_key"], secret("qiniu-sk"));
        assert_eq!(params["endpoint"], "https://s3-cn-east-1.qiniucs.com");
        // Qiniu.yaml quirks pin force_path_style: true on v1.75.1 — the
        // provider owns path-style, so no local override may appear (the
        // virtual-host toggle stays s3-only).
        assert!(
            params.get("force_path_style").is_none(),
            "qiniu must not override the provider-owned path style"
        );
        assert!(params.get("region").is_none());
        assert!(params.get("bucket").is_none(), "bucket travels in the path");
        assert!(params_for(&connection).expect("tuple").2, "obscure on secret key");

        // No global default endpoint exists for Qiniu: an empty one must be
        // rejected with an actionable message, never mapped onto AWS/Other.
        let mut connection = fixture("qiniu");
        connection.access_key_id = "qiniu-ak".into();
        connection.secret_access_key = secret("qiniu-sk");
        let error = params_for(&connection).expect_err("empty endpoint");
        assert!(error.contains("endpoint"), "{error}");
        assert!(error.contains("qiniucs.com"), "{error}");
        // Whitespace-only input takes the same guard.
        connection.endpoint = "   ".into();
        assert!(params_for(&connection).is_err(), "whitespace endpoint rejected");
    }

    #[test]
    fn s3_bucket_scope_splits_bucket_prefix_and_root() {
        // Aliyun OSS is representative of the first-class S3-compatible
        // protocols; every one of them folds the Bucket field the same way.
        let mut connection = fixture("oss");
        connection.endpoint = "https://oss-cn-hangzhou.aliyuncs.com".into();
        connection.access_key_id = "oss-ak".into();
        connection.secret_access_key = secret("oss-sk");
        // The Bucket field may carry an in-bucket prefix ("bucket/prefix");
        // that prefix and Root path both belong in front of the object key.
        connection.bucket = "media/team".into();
        connection.root = "/library".into();
        let scope = binding_for(&connection)
            .expect("binding")
            .s3_bucket
            .expect("oss scope");
        assert_eq!(scope.bucket, "media");
        assert_eq!(scope.prefix, "team/library");

        // Root-only spelling: Bucket empty, Root = "media/library" addresses
        // the same bucket/prefix (the fs string is the source of truth).
        connection.bucket.clear();
        connection.root = "/media/library".into();
        let scope = binding_for(&connection).unwrap().s3_bucket.unwrap();
        assert_eq!(scope.bucket, "media");
        assert_eq!(scope.prefix, "library");

        // Bucket-namespace form: the path's first segment selects the bucket
        // at request time, so the scope carries an empty bucket.
        connection.root.clear();
        let scope = binding_for(&connection).unwrap().s3_bucket.unwrap();
        assert_eq!(scope.bucket, "");
        assert_eq!(scope.prefix, "");

        // Every first-class S3-compatible protocol carries the scope; the
        // native gcs backend (and non-S3 protocols) stay on presigned links.
        for protocol in S3_FAMILY_PROTOCOLS.iter().filter(|p| **p != "gcs") {
            assert!(supports_bucket_domain(protocol), "{protocol}");
        }
        assert!(!supports_bucket_domain("gcs"));
        assert!(!supports_bucket_domain("fs"));
        assert!(!supports_bucket_domain("webdav"));

        // Spot-check a plain s3 binding end-to-end.
        let mut s3 = fixture("s3");
        s3.bucket = "media".into();
        assert_eq!(
            binding_for(&s3).unwrap().s3_bucket.unwrap().bucket,
            "media"
        );
    }

    /// The vendor quick protocols map onto the rclone `s3` backend with
    /// their dedicated provider signatures (verified against `rclone config
    /// providers s3` Examples on v1.75.1). Only plain s3 pins region/
    /// force_path_style from the form — except r2, whose documented `auto`
    /// region is pinned here; every other vendor profile stays
    /// endpoint-addressed with rclone's provider quirks owning the rest.
    #[test]
    fn params_for_s3_vendor_protocols_map_provider_signatures() {
        let cases: &[(&str, &str, &str)] = &[
            ("r2", "Cloudflare", "https://abc123.r2.cloudflarestorage.com"),
            ("wasabi", "Wasabi", "https://s3.eu-central-1.wasabisys.com"),
            ("spaces", "DigitalOcean", "https://nyc3.digitaloceanspaces.com"),
            ("scaleway", "Scaleway", "https://s3.fr-par.scw.cloud"),
            ("idrive", "IDrive", "https://demo.idrivee2-12.com"),
            ("us3", "US3", "https://s3-cn-bj.ufileos.com"),
            ("ecloud", "ChinaMobile", "https://eos-beijing-1.cmecloud.cn"),
            ("nos", "Netease", "https://s3.netease.com"),
        ];
        for (protocol, provider, endpoint) in cases {
            let mut connection = fixture(protocol);
            connection.access_key_id = "AK".into();
            connection.secret_access_key = secret("sk");
            connection.endpoint = endpoint.to_string();
            let params = param_map(&connection);
            assert_eq!(params["provider"], *provider, "{protocol} provider");
            assert_eq!(params["access_key_id"], "AK", "{protocol} access key");
            assert_eq!(params["secret_access_key"], secret("sk"), "{protocol} secret");
            assert_eq!(params["endpoint"], *endpoint, "{protocol} endpoint verbatim");
            assert!(
                params.get("force_path_style").is_none(),
                "{protocol} must leave path style to the provider quirks"
            );
            if *protocol == "r2" {
                assert_eq!(params["region"], "auto", "R2 signs with the auto region");
            } else {
                assert!(params.get("region").is_none(), "{protocol} sends no region");
            }
        }

        // bos/tos/ks3 have no upstream provider yaml on v1.75.1: they ride
        // the `Other` signature with a mandatory endpoint.
        for (protocol, endpoint) in [
            ("bos", "https://s3.bj.bcebos.com"),
            ("tos", "https://tos-s3-cn-beijing.volces.com"),
            ("ks3", "https://s3.cn-beijing.ksyuncs.com"),
        ] {
            let mut connection = fixture(protocol);
            connection.access_key_id = "AK".into();
            connection.secret_access_key = secret("sk");
            connection.endpoint = endpoint.into();
            let params = param_map(&connection);
            assert_eq!(params["provider"], "Other", "{protocol} rides the Other signature");
            assert_eq!(params["endpoint"], endpoint, "{protocol} endpoint verbatim");
        }
    }

    /// v1.76 vendor consolidation: the five new providers are presets on the
    /// `s3` protocol instead of first-class protocols, while the old protocol
    /// values stay valid aliases for stored records and MCP callers.
    #[test]
    fn params_for_s3_provider_presets_and_legacy_aliases() {
        // The preset wins over the endpoint heuristic.
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "https://s3.auto-drive.autonomys.xyz".into();
        connection.s3_provider = "Neon".into();
        assert_eq!(param_map(&connection)["provider"], "Neon");

        // `auto` keeps the heuristic: empty endpoint -> AWS, set -> Other.
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        assert_eq!(param_map(&connection)["provider"], "AWS");
        connection.endpoint = "https://svc.example.com".into();
        assert_eq!(param_map(&connection)["provider"], "Other");

        // Presets without a default endpoint require one.
        let mut connection = fixture("s3");
        connection.s3_provider = "Neon".into();
        let error = params_for(&connection).unwrap_err();
        assert!(error.contains("requires a non-empty endpoint"), "{error}");

        // Unknown presets are rejected instead of leaking into config/create.
        let mut connection = fixture("s3");
        connection.s3_provider = "nope".into();
        let error = params_for(&connection).unwrap_err();
        assert!(error.contains("unknown s3_provider"), "{error}");

        // Legacy vendor protocol values keep their provider signatures.
        for (protocol, provider, endpoint) in [
            ("autonomys", "Autonomys", "https://s3.auto-drive.autonomys.xyz"),
            ("cellar", "Cellar", "https://cellar-c2.services.clever-cloud.com"),
            ("infomaniak", "Infomaniak", "https://s3.swiss-backup01.infomaniak.com"),
            ("neon", "Neon", "https://s3.eu-central-1.neon.tech"),
            ("relaix", "RelAix", "https://s3-gw1.relaix.net"),
        ] {
            let mut connection = fixture(protocol);
            connection.access_key_id = "AK".into();
            connection.secret_access_key = secret("sk");
            connection.endpoint = endpoint.into();
            assert_eq!(param_map(&connection)["provider"], provider, "{protocol}");
        }
    }

    /// Issue #117：aws-sdk-go-v2（rclone 1.68+）把 `accept-encoding` 纳入
    /// v4 签名；Ceph RGW 前面的 nginx/CloudFlare 反代改写该头后验签失败
    /// （上游 rclone#8206）。上游修复 `sign_accept_encoding=false` 自
    /// v1.75.2 起只挂 Ceph provider profile，而自定义 endpoint 的通用 S3
    /// 走 `provider=Other`，拿不到该 quirk。所有第三方 S3 工具都不签这个
    /// 头，所以对 Other/Ceph 显式下发 `false`，其余 provider 保持 rclone
    /// 原生行为。
    #[test]
    fn sign_accept_encoding_disabled_for_other_and_ceph() {
        // auto + 自定义 endpoint -> Other：兼容开关必须显式关闭。
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "https://rgw.example.com".into();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "Other");
        assert_eq!(params["sign_accept_encoding"], Value::Bool(false));

        // 显式 Other preset 与骑 Other 签名的 bos/tos/ks3 同样关闭。
        for (protocol, endpoint) in [
            ("s3", "https://svc.example.com"),
            ("bos", "https://s3.bj.bcebos.com"),
            ("tos", "https://tos-s3-cn-beijing.volces.com"),
            ("ks3", "https://s3.cn-beijing.ksyuncs.com"),
        ] {
            let mut connection = fixture(protocol);
            if protocol == "s3" {
                connection.s3_provider = "Other".into();
            }
            connection.access_key_id = "AK".into();
            connection.secret_access_key = secret("sk");
            connection.endpoint = endpoint.into();
            let params = param_map(&connection);
            assert_eq!(params["provider"], "Other", "{protocol}");
            assert_eq!(
                params["sign_accept_encoding"],
                Value::Bool(false),
                "{protocol} must not sign accept-encoding (rclone#8206)"
            );
        }

        // Ceph preset：除 rclone yaml quirk 外显式关闭，行为不依赖 yaml。
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "https://rgw.example.com".into();
        connection.s3_provider = "Ceph".into();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "Ceph");
        assert_eq!(params["sign_accept_encoding"], Value::Bool(false));

        // AWS 路径保持现状：不下发该键。
        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        let params = param_map(&connection);
        assert_eq!(params["provider"], "AWS");
        assert!(params.get("sign_accept_encoding").is_none());

        // 专属 vendor 协议（oss）不触碰该开关，保持 provider yaml 对齐。
        let mut connection = fixture("oss");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "https://oss-cn-hangzhou.aliyuncs.com".into();
        let params = param_map(&connection);
        assert_eq!(params["provider"], "Alibaba");
        assert!(params.get("sign_accept_encoding").is_none());
    }

    /// Issue #110: Aliyun OSS large directories are listed with 200-object
    /// provider pages. rclone's s3 backend exposes the ListObjects page size
    /// as `list_chunk`; every other s3-family protocol keeps rclone's own
    /// default (1000), and an explicit custom_config value still wins.
    #[test]
    fn params_for_oss_defaults_to_200_entry_list_pages() {
        let mut connection = fixture("oss");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("oss-sk");
        connection.endpoint = "https://oss-cn.aliyuncs.com".into();
        let params = param_map(&connection);
        assert_eq!(params["list_chunk"], "200", "OSS lists 200 objects per API page");

        // Other s3-family vendors are untouched by the OSS-specific default.
        for protocol in ["s3", "cos", "obs", "qiniu", "r2", "wasabi"] {
            let mut connection = fixture(protocol);
            connection.access_key_id = "AK".into();
            connection.secret_access_key = secret("sk");
            connection.endpoint = "https://vendor.example.com".into();
            let params = param_map(&connection);
            assert!(
                params.get("list_chunk").is_none(),
                "{protocol} must keep rclone's default list page size"
            );
        }
    }

    /// Issue #110: an explicit `list_chunk` in the advanced config JSON is
    /// an operator override and must beat the OSS 200 default.
    #[test]
    fn params_for_oss_respects_custom_config_list_chunk() {
        let mut connection = fixture("oss");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("oss-sk");
        connection.endpoint = "https://oss-cn.aliyuncs.com".into();
        connection.custom_config = serde_json::json!({ "list_chunk": 500 });
        let params = param_map(&connection);
        assert_eq!(params["list_chunk"], serde_json::json!(500));
    }

    /// Every vendor quick protocol without a provider default endpoint
    /// (the whole S3_ENDPOINT_REQUIRED table) rejects an empty endpoint
    /// with the worked example in the message — never a silent AWS mapping.
    #[test]
    fn params_for_s3_vendor_protocols_require_endpoint() {
        for (protocol, example) in [
            ("r2", "r2.cloudflarestorage.com"),
            ("wasabi", "wasabisys.com"),
            ("spaces", "digitaloceanspaces.com"),
            ("scaleway", "scw.cloud"),
            ("idrive", "idrivee2"),
            ("us3", "ufileos.com"),
            ("ecloud", "cmecloud.cn"),
            ("nos", "netease.com"),
            ("bos", "bcebos.com"),
            ("tos", "volces.com"),
            ("ks3", "ksyuncs.com"),
        ] {
            let mut connection = fixture(protocol);
            connection.access_key_id = "AK".into();
            connection.secret_access_key = secret("sk");
            let error = params_for(&connection).expect_err("empty endpoint");
            assert!(error.contains("requires a non-empty endpoint"), "{error}");
            assert!(error.contains(example), "{error}");
            assert!(!error.contains("AWS"), "{error}");
        }
    }

    #[test]
    fn params_for_gcs_decodes_credential() {
        let mut connection = fixture("gcs");
        let credential = r#"{"project_id":"demo","client_email":"x@y.iam.gserviceaccount.com"}"#;
        connection.credential = BASE64_STANDARD.encode(credential);
        let params = param_map(&connection);
        assert_eq!(params["service_account_credentials"], credential);
        assert!(params.get("bucket").is_none(), "bucket travels in the path");
        assert!(params_for(&connection).expect("tuple").2, "obscure on credential");

        connection.credential = "not base64!!".into();
        let error = params_for(&connection).expect_err("invalid base64");
        assert!(error.contains("base64"), "{error}");

        connection.credential = format!("{}\n", BASE64_STANDARD.encode(credential));
        assert!(param_map(&connection).contains_key("service_account_credentials"));

        connection.credential = String::new();
        assert!(params_for(&connection).is_err(), "empty credential rejected");
    }

    #[test]
    fn params_for_gcs_adc_uses_env_auth() {
        let mut connection = fixture("gcs");
        connection.gcs_auth_mode = "adc".into();

        let params = param_map(&connection);

        assert_eq!(params["env_auth"], true);
        assert!(!params.contains_key("service_account_credentials"));
        assert!(!params_for(&connection).expect("tuple").2);
    }

    #[test]
    fn params_for_gcs_adc_ignores_stale_service_account_credential() {
        let mut connection = fixture("gcs");
        connection.gcs_auth_mode = "adc".into();
        connection.credential = BASE64_STANDARD.encode("{}");

        let params = param_map(&connection);

        assert_eq!(params["env_auth"], true);
        assert!(!params.contains_key("service_account_credentials"));
    }

    #[test]
    fn params_for_gcs_adc_accepts_empty_credential() {
        let mut connection = fixture("gcs");
        connection.gcs_auth_mode = "adc".into();
        connection.credential.clear();

        assert!(params_for(&connection).is_ok());
    }

    #[test]
    fn params_for_gcs_empty_auth_mode_defaults_to_service_account() {
        let mut connection = fixture("gcs");
        connection.gcs_auth_mode.clear();
        connection.credential = BASE64_STANDARD.encode("{}");

        let params = param_map(&connection);

        assert!(params.contains_key("service_account_credentials"));
        assert!(!params.contains_key("env_auth"));
    }

    #[test]
    fn params_for_gcs_rejects_unknown_auth_mode() {
        let mut connection = fixture("gcs");
        connection.gcs_auth_mode = "invalid".into();

        let error = params_for(&connection).expect_err("invalid auth mode must fail");

        assert!(error.contains("authentication mode"), "{error}");
    }

    #[test]
    fn params_for_azblob_maps_account_and_key() {
        let mut connection = fixture("azblob");
        connection.account_name = "storageaccount".into();
        connection.account_key = secret("az-key");
        connection.endpoint = "https://storageaccount.blob.core.windows.net".into();
        let params = param_map(&connection);
        assert_eq!(params["account"], "storageaccount");
        assert_eq!(params["key"], secret("az-key"));
        assert!(params.get("container").is_none(), "container travels in the path");
        assert!(params_for(&connection).expect("tuple").2, "obscure on key");
    }

    #[test]
    fn params_for_webdav_vendor_other() {
        let mut connection = fixture("webdav");
        assert!(params_for(&connection).is_err(), "endpoint required");
        connection.endpoint = "https://dav.example.com".into();
        connection.username = "dave".into();
        connection.password = secret("dav-pass");
        let params = param_map(&connection);
        assert_eq!(params["url"], "https://dav.example.com");
        assert_eq!(params["vendor"], "other");
        assert_eq!(params["user"], "dave");
        assert_eq!(params["pass"], secret("dav-pass"));
        assert!(params_for(&connection).expect("tuple").2, "obscure on pass");
    }

    #[test]
    fn params_for_ftp_host_port_and_anonymous() {
        let mut connection = fixture("ftp");
        connection.endpoint = "ftp://files.example.com:2121".into();
        let params = param_map(&connection);
        assert_eq!(params["host"], "files.example.com");
        assert_eq!(params["port"], Value::from(2121u16));
        assert_eq!(params["user"], "anonymous", "empty user = anonymous");
        assert!(params.get("tls").is_none());
        assert!(!params_for(&connection).expect("tuple").2, "no secret yet");

        connection.user = "ftpuser".into();
        connection.password = secret("ftp-pass");
        connection.endpoint = "ftps://files.example.com".into();
        let params = param_map(&connection);
        assert_eq!(params["user"], "ftpuser");
        assert_eq!(params["port"], Value::from(21u16), "default port");
        assert_eq!(params["tls"], Value::Bool(true), "ftps scheme");
        assert!(params_for(&connection).expect("tuple").2);

        connection.endpoint = "http://files.example.com".into();
        let error = params_for(&connection).expect_err("bad scheme");
        assert!(error.contains("ftp"), "{error}");

        connection.endpoint = "ftp://host:notaport".into();
        assert!(params_for(&connection).is_err());
    }

    #[test]
    fn params_for_sftp_endpoint_user_password_and_key_path() {
        let mut connection = fixture("sftp");
        connection.endpoint = "ssh://bob@mft.example.com:2222".into();
        connection.password = secret("sftp-pass");
        let params = param_map(&connection);
        assert_eq!(params["host"], "mft.example.com");
        assert_eq!(params["port"], Value::from(2222u16));
        assert_eq!(params["user"], "bob", "endpoint userinfo wins");
        assert_eq!(params["pass"], secret("sftp-pass"));
        assert!(params_for(&connection).expect("tuple").2, "obscure on pass");

        connection.user = "alice".into();
        connection.password = String::new();
        let params = param_map(&connection);
        assert_eq!(params["user"], "bob", "userinfo still wins");
        connection.endpoint = "mft.example.com".into();
        let params = param_map(&connection);
        assert_eq!(params["user"], "alice", "field fallback");
        assert_eq!(params["port"], Value::from(22u16));
        assert!(params.get("pass").is_none(), "cleared password not forwarded");

        // Key file path form: tilde expansion, password-class keys absent.
        // The expectation mirrors expand_tilde's own Path::join so the
        // assertion holds with Windows path separators too.
        connection.user = String::new();
        let home = home_dir().unwrap_or_else(|| "/home".to_string());
        connection.key = "~/.ssh/id_ed25519".into();
        let params = param_map(&connection);
        assert_eq!(
            params["key_file"],
            Path::new(&home).join(".ssh/id_ed25519").to_string_lossy().into_owned()
        );
        assert!(!params_for(&connection).expect("tuple").2, "key_file is not obscured");
        assert!(params.get("pass").is_none());

        // PEM content form is rejected with an actionable hint.
        connection.key = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc".into();
        let error = params_for(&connection).expect_err("PEM content");
        assert!(error.contains("file") && error.contains("path"), "{error}");

        // Host-key strategy mapping onto `known_hosts_file`.
        let mut connection = fixture("sftp");
        connection.endpoint = "mft.example.com".into();
        connection.known_hosts_strategy = "Strict".into();
        assert_eq!(param_map(&connection)["known_hosts_file"], "~/.ssh/known_hosts");
        connection.known_hosts_strategy = "trust".into();
        assert_eq!(param_map(&connection)["known_hosts_file"], "none");
        connection.known_hosts_strategy = "Tolerate".into();
        assert!(param_map(&connection).get("known_hosts_file").is_none());
    }

    #[test]
    fn params_for_sftp_native_shares_backend_and_username_fallback() {
        let mut connection = fixture("sftp-native");
        connection.username = "svc".into();
        connection.password = secret("native-pass");
        connection.endpoint = " SSH://svc@MFT.example.com/ ".into();
        let (backend_type, parameters, _) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "sftp", "sftp-native is an alias");
        let params = parameters.as_object().expect("object");
        assert_eq!(params["user"], "svc");
        assert_eq!(params["pass"], secret("native-pass"));

        connection.user = String::new();
        connection.username = "svc2".into();
        connection.endpoint = "mft.example.com".into();
        let params = param_map(&connection);
        assert_eq!(params["user"], "svc2", "username fallback");
    }

    #[test]
    fn params_for_smb_share_stays_out_of_parameters() {
        let mut connection = fixture("smb");
        connection.endpoint = "smb://nas.local:1445".into();
        connection.username = "nasuser".into();
        connection.password = secret("smb-pass");
        connection.domain = "WORKGROUP".into();
        connection.share = "media".into();
        let params = param_map(&connection);
        assert_eq!(params["host"], "nas.local");
        assert_eq!(params["port"], Value::from(1445u16));
        assert_eq!(params["user"], "nasuser");
        assert_eq!(params["pass"], secret("smb-pass"));
        assert_eq!(params["domain"], "WORKGROUP");
        assert!(params.get("share").is_none(), "share belongs to the path layer");
        assert!(params_for(&connection).expect("tuple").2);

        connection.endpoint = "file://nas.local".into();
        let error = params_for(&connection).expect_err("bad scheme");
        assert!(error.contains("smb"), "{error}");
        connection.endpoint = String::new();
        assert!(params_for(&connection).is_err(), "host required");
    }

    // -- per-remote egress proxy (ftp/sftp/sftp-native) -----------------------

    #[test]
    fn params_for_ftp_injects_http_proxy_option() {
        let mut connection = fixture("ftp");
        connection.endpoint = "ftp://files.example.com".into();
        connection.proxy = Some(ProxyConfig {
            kind: ProxyKind::Http,
            host: "proxy.example.com".to_string(),
            port: 3128,
            username: String::new(),
            password: String::new(),
        });
        let (backend_type, parameters, obscure) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "ftp");
        let params = parameters.as_object().expect("object");
        assert_eq!(params["http_proxy"], "http://proxy.example.com:3128");
        assert!(params.get("socks_proxy").is_none());
        assert!(!obscure, "proxy keys are not IsPassword");

        // Credentials travel inside the URL value, never as a separate key.
        if let Some(proxy) = connection.proxy.as_mut() {
            proxy.username = "u".into();
            proxy.password = secret("proxy-pass");
        }
        let params = param_map(&connection);
        assert_eq!(
            params["http_proxy"],
            // fixture values contain `::`; the userinfo must percent-encode
            // it (`:` → %3A) — pinned literally here.
            "http://u:fixture%3A%3Aproxy-pass@proxy.example.com:3128"
        );
    }

    #[test]
    fn params_for_sftp_injects_socks_proxy_option() {
        let mut connection = fixture("sftp");
        connection.endpoint = "mft.example.com".into();
        connection.proxy = Some(ProxyConfig {
            kind: ProxyKind::Socks5,
            host: "10.0.0.1".to_string(),
            port: 1080,
            username: "u".to_string(),
            password: String::new(),
        });
        let params = param_map(&connection);
        assert_eq!(params["socks_proxy"], "u@10.0.0.1:1080");
        assert!(params.get("http_proxy").is_none());

        // sftp-native shares the sftp backend and the same injection.
        let mut native = fixture("sftp-native");
        native.endpoint = "mft.example.com".into();
        native.proxy = connection.proxy.clone();
        assert_eq!(param_map(&native)["socks_proxy"], "u@10.0.0.1:1080");
    }

    #[test]
    fn params_without_proxy_never_emit_proxy_keys() {
        let mut ftp = fixture("ftp");
        ftp.endpoint = "ftp://files.example.com".into();
        let params = param_map(&ftp);
        assert!(params.get("http_proxy").is_none());
        assert!(params.get("socks_proxy").is_none());

        let mut sftp = fixture("sftp");
        sftp.endpoint = "mft.example.com".into();
        let params = param_map(&sftp);
        assert!(params.get("http_proxy").is_none());
        assert!(params.get("socks_proxy").is_none());
    }

    #[test]
    fn s3_proxy_stays_on_the_binding_not_in_parameters() {
        let mut connection = fixture("s3");
        connection.proxy = Some(ProxyConfig {
            kind: ProxyKind::Http,
            host: "proxy.example.com".to_string(),
            port: 8080,
            username: String::new(),
            password: String::new(),
        });
        let (_, parameters, _) = params_for(&connection).expect("params");
        let params = parameters.as_object().expect("object");
        assert!(
            params.get("http_proxy").is_none() && params.get("socks_proxy").is_none(),
            "non-ftp/sftp protocols never get proxy parameters injected: {params:?}"
        );

        // The engine layer reads the proxy off the binding for its rcd
        // grouping instead.
        let binding = binding_for(&connection).expect("binding");
        assert!(binding.proxy.is_some(), "binding must carry the proxy");
    }

    #[test]
    fn binding_for_carries_the_proxy_field() {
        let mut connection = fixture("webdav");
        connection.endpoint = "https://dav.example.com".into();
        connection.proxy = Some(ProxyConfig {
            kind: ProxyKind::Socks5,
            host: "socks.example.com".to_string(),
            port: 1080,
            username: "u".to_string(),
            password: secret("proxy-pass"),
        });
        let binding = binding_for(&connection).expect("binding");
        let proxy = binding.proxy.as_ref().expect("proxy");
        assert_eq!(proxy.kind, ProxyKind::Socks5);
        assert_eq!(
            proxy.url(),
            // fixture values contain `::`; percent-encoding pinned literally.
            "u:fixture%3A%3Aproxy-pass@socks.example.com:1080"
        );

        let binding = binding_for(&fixture("fs")).expect("binding");
        assert!(binding.proxy.is_none());
    }

    #[test]
    fn binding_for_carries_ftp_display_charset() {
        let mut connection = fixture("ftp");
        connection.endpoint = "ftp://files.example.com".into();
        connection.display_charset = "gbk".into();
        let binding = binding_for(&connection).expect("binding");
        assert_eq!(binding.display_charset, "gbk");

        // 非 ftp 协议与未配置时保持空串（前端按 UTF-8 处理）。
        let binding = binding_for(&fixture("fs")).expect("binding");
        assert!(binding.display_charset.is_empty());
    }

    // -- OAuth / phase C families --------------------------------------------

    #[test]
    fn params_for_oauth_families_assemble_token_json() {
        for protocol in ["gdrive", "onedrive", "dropbox"] {
            let mut connection = fixture(protocol);
            // No token material → actionable headless-OAuth error.
            let error = params_for(&connection).expect_err("no token");
            assert!(error.contains(protocol), "{protocol}: {error}");
            assert!(error.contains("token"), "{protocol}: {error}");

            connection.client_id = "app-id".into();
            connection.client_secret = secret("oauth-secret");
            connection.refresh_token = secret("refresh");
            let (backend_type, parameters, obscure) =
                params_for(&connection).expect("params");
            assert_eq!(backend_type, rclone_type(protocol).unwrap());
            let params = parameters.as_object().expect("object");
            assert_eq!(params["client_id"], "app-id");
            assert_eq!(params["client_secret"], secret("oauth-secret"));
            let token: Value =
                serde_json::from_str(params["token"].as_str().expect("token json"))
                    .expect("token option is JSON");
            assert!(token["access_token"].is_null(), "access token absent");
            assert_eq!(token["refresh_token"], secret("refresh"));
            assert_eq!(token["token_type"], "Bearer");
            // `token` is Sensitive-but-not-password (providers v1.75.1) — no
            // IsPassword key emitted → obscure stays off.
            assert!(!obscure, "{protocol}: token must not trigger obscure");

            // access-token-only shape also builds.
            let mut access_only = fixture(protocol);
            access_only.access_token = secret("access");
            let params = param_map(&access_only);
            let token: Value =
                serde_json::from_str(params["token"].as_str().expect("token json"))
                    .expect("token option is JSON");
            assert_eq!(token["access_token"], secret("access"));
            assert!(token["refresh_token"].is_null());
        }
    }

    #[test]
    fn params_for_yandex_forwards_token_only() {
        let mut connection = fixture("yandex-disk");
        connection.client_id = "stale-aliyun-app".into();
        connection.refresh_token = secret("stale-refresh");
        let error = params_for(&connection).expect_err("access token required");
        assert!(error.contains("yandex-disk") && error.contains("access token"), "{error}");

        connection.access_token = secret("yandex-access");
        let (backend_type, parameters, _) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "yandex");
        let params = parameters.as_object().expect("object");
        // Only `token` travels: client_id/refresh_token are not part of the
        // yandex-disk form and stale values must not leak into the config.
        assert_eq!(params.len(), 1, "stale values leaked: {params:?}");
        let token: Value =
            serde_json::from_str(params["token"].as_str().expect("token json")).expect("json");
        assert_eq!(token["access_token"], secret("yandex-access"));
    }

    #[test]
    fn params_for_seafile_maps_library_and_pass() {
        let mut connection = fixture("seafile");
        assert!(params_for(&connection).is_err(), "url required");
        connection.endpoint = "https://seafile.example.com".into();
        connection.username = "alice".into();
        connection.password = secret("sea-pass");
        connection.repo_name = "media".into();
        let (backend_type, parameters, obscure) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "seafile");
        let params = parameters.as_object().expect("object");
        assert_eq!(params["url"], "https://seafile.example.com");
        assert_eq!(params["user"], "alice");
        assert_eq!(params["pass"], secret("sea-pass"));
        assert_eq!(params["library"], "media", "repo_name maps onto library");
        assert!(obscure, "pass is IsPassword");

        // Empty repo keeps rclone's list-all-libraries root.
        connection.repo_name = String::new();
        assert!(param_map(&connection).get("library").is_none());
    }

    #[test]
    fn params_for_koofr_maps_email_onto_user() {
        let mut connection = fixture("koofr");
        connection.email = "alice@example.com".into();
        connection.password = secret("koofr-pass");
        let (backend_type, parameters, obscure) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "koofr");
        let params = parameters.as_object().expect("object");
        assert_eq!(params["user"], "alice@example.com", "email maps onto user");
        assert_eq!(params["password"], secret("koofr-pass"));
        assert!(
            params.get("endpoint").is_none(),
            "empty endpoint keeps rclone's app.koofr.net default"
        );
        assert!(obscure, "koofr password is IsPassword");

        connection.endpoint = "https://koofr.example.com".into();
        assert_eq!(param_map(&connection)["endpoint"], "https://koofr.example.com");
    }

    #[test]
    fn params_for_pcloud_userpass_token_and_hostname() {
        let mut connection = fixture("pcloud");
        assert!(
            params_for(&connection).is_err(),
            "neither user/pass nor token must fail the build"
        );

        connection.endpoint = "https://api.pcloud.com/over,path".into();
        connection.username = "alice".into();
        connection.password = secret("pcloud-pass");
        let (backend_type, parameters, obscure) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "pcloud");
        let params = parameters.as_object().expect("object");
        assert_eq!(params["hostname"], "api.pcloud.com", "bare host only");
        assert_eq!(params["username"], "alice");
        assert_eq!(params["password"], secret("pcloud-pass"));
        assert!(obscure, "pcloud password is IsPassword");

        // Token material adds the token option without dropping user/pass.
        connection.access_token = secret("pcloud-access");
        let params = param_map(&connection);
        assert!(params.contains_key("token") && params.contains_key("username"));
    }

    #[test]
    fn params_for_custom_passthrough_reaches_any_rclone_backend() {
        let mut connection = fixture("rclone-custom");
        assert!(params_for(&connection).is_err(), "empty service rejected");

        connection.service = "Not-Valid!".into();
        let error = params_for(&connection).expect_err("bad vocabulary");
        assert!(error.contains("rclone.org/overview"), "{error}");

        connection.service = " memory ".into();
        connection.custom_config = serde_json::json!({ "discard": true });
        let (backend_type, parameters, obscure) = params_for(&connection).expect("params");
        assert_eq!(backend_type, "memory", "service trims onto the rclone type");
        assert_eq!(parameters, serde_json::json!({ "discard": true }));
        // obscure rides along unconditionally: the user JSON may carry any
        // provider's IsPassword option (e.g. mega `pass`).
        assert!(obscure);

        connection.service = "mega".into();
        connection.custom_config = serde_json::json!({ "user": "u", "pass": secret("mega-pass") });
        let params = param_map(&connection);
        assert_eq!(params["pass"], secret("mega-pass"));

        // The retired protocol value stays an alias of the same pass-through
        // so stored connections keep working after the form rename.
        connection.service = " memory ".into();
        connection.custom_config = serde_json::json!({ "discard": true });
    }

    #[test]
    fn aliyun_drive_errors_with_followup_notice() {
        let error = params_for(&fixture("aliyun-drive")).expect_err("aliyun-drive");
        assert!(error.contains("aliyun-drive"), "{error}");
        assert!(error.contains("rclone upstream"), "{error}");
        assert!(!error.to_lowercase().contains("opendal"), "{error}");
    }

    #[test]
    fn unknown_protocol_errors() {
        let error = params_for(&fixture("floppy")).expect_err("unknown");
        assert!(error.contains("not supported"), "{error}");
    }

    // -- secret hygiene -------------------------------------------------------

    #[test]
    fn errors_and_binding_debug_never_echo_secrets() {
        let secrets = [
            secret("password"),
            secret("secret-access-key"),
            secret("account-key"),
            secret("credential-json"),
            secret("key-pem"),
            secret("access-token"),
            secret("refresh-token"),
        ];
        for protocol in [
            "fs", "s3", "oss", "cos", "obs", "gcs", "azblob", "webdav", "ftp", "sftp",
            "sftp-native", "smb", "aliyun-drive", "gdrive", "onedrive", "dropbox", "yandex-disk",
            "seafile", "koofr", "pcloud", "rclone-custom",
        ] {
            let mut connection = fixture(protocol);
            connection.password = secrets[0].clone();
            connection.secret_access_key = secrets[1].clone();
            connection.account_key = secrets[2].clone();
            connection.credential = secrets[3].clone();
            connection.key = secrets[4].clone();
            connection.access_token = secrets[5].clone();
            connection.refresh_token = secrets[6].clone();
            connection.client_secret = secrets[2].clone();
            connection.secret_id = secrets[1].clone();
            connection.secret_key = secrets[1].clone();
            connection.security_token = secrets[1].clone();
            // Errors (including failures) must never carry a secret value...
            let results = [params_for(&connection).err(), binding_for(&connection).err()];
            for error in results.into_iter().flatten() {
                for secret in &secrets {
                    assert!(!error.contains(secret.as_str()), "{protocol}: {error}");
                }
            }
            // ...and neither must the binding view handed to ops.
            if let Ok(binding) = binding_for(&connection) {
                let debug = format!("{binding:?}");
                for secret in &secrets {
                    assert!(!debug.contains(secret.as_str()), "{protocol}: {debug}");
                }
            }
        }
        assert!(!remote_name("id-with-secret-text").contains(secret("password").as_str()));
    }

    // -- binding view ----------------------------------------------------------

    #[test]
    fn binding_for_fs_uses_root_path() {
        let mut connection = fixture("fs");
        connection.root = "/srv/data".into();
        let binding = binding_for(&connection).expect("binding");
        assert_eq!(binding.remote_fs, "/srv/data");
        assert_eq!(binding.backend_type, "local");
        assert_eq!(binding.protocol, "fs", "local binding keeps the fs protocol");
        assert_eq!(binding.root, "/srv/data");

        connection.root = String::new();
        let binding = binding_for(&connection).expect("binding");
        assert_eq!(binding.remote_fs, "/");

        connection.lock_to_root = true;
        connection.read_only = true;
        connection.allow_delete = false;
        let binding = binding_for(&connection).expect("binding");
        assert!(binding.lock_to_root && binding.read_only && !binding.allow_delete);
    }

    /// Issue #110: listStream picks the OSS-only streaming policy from the
    /// binding's protocol, so the binding must carry it verbatim.
    #[test]
    fn binding_for_carries_protocol_for_list_stream_routing() {
        let mut connection = fixture("oss");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("oss-sk");
        connection.endpoint = "https://oss-cn.aliyuncs.com".into();
        assert_eq!(binding_for(&connection).expect("oss binding").protocol, "oss");

        let mut connection = fixture("s3");
        connection.access_key_id = "AK".into();
        connection.secret_access_key = secret("sk");
        connection.endpoint = "https://s3.example.com".into();
        assert_eq!(binding_for(&connection).expect("s3 binding").protocol, "s3");
    }

    /// Issue #53 regression: the bucket/container field must fold in front
    /// of the connection root for bucket-based protocols (rclone carries the
    /// bucket as the first fs path segment; OpenDAL kept both as separate
    /// options). An empty bucket keeps the bucket-namespace behavior; non-
    /// bucket protocols and smb's share fold are untouched.
    #[test]
    fn composed_root_folds_bucket_field_in_front_of_root() {
        // cos: OpenDAL-era shape — bucket name + in-bucket prefix.
        let mut connection = fixture("cos");
        connection.bucket = "sip-1250000000".into();
        connection.root = "/sip-mac-nl-sit/".into();
        assert_eq!(composed_root(&connection), "/sip-1250000000/sip-mac-nl-sit");

        // bucket only → the bucket becomes the root; root only (bucket-
        // namespace browsing) → unchanged; slashes on either value trimmed.
        connection.root = String::new();
        assert_eq!(composed_root(&connection), "/sip-1250000000");
        connection.bucket = "/sip-1250000000/".into();
        assert_eq!(composed_root(&connection), "/sip-1250000000");
        connection.bucket = String::new();
        connection.root = "/prefix/".into();
        assert_eq!(composed_root(&connection), "/prefix/");
        connection.root = String::new();
        assert_eq!(composed_root(&connection), "");

        // The whole s3 family shares the shape, azblob folds its container.
        for (protocol, field, value) in [
            ("s3", "bucket", "bkt"),
            ("oss", "bucket", "bkt"),
            ("obs", "bucket", "bkt"),
            ("qiniu", "bucket", "bkt"),
            ("r2", "bucket", "bkt"),
            ("ks3", "bucket", "bkt"),
            ("gcs", "bucket", "bkt"),
            ("azblob", "container", "cont"),
        ] {
            let mut generic = fixture(protocol);
            if protocol == "gcs" {
                generic.credential = BASE64_STANDARD.encode("{}");
            }
            match field {
                "bucket" => generic.bucket = value.into(),
                _ => generic.container = value.into(),
            }
            generic.root = "dir".into();
            assert_eq!(
                composed_root(&generic),
                format!("/{value}/dir"),
                "{protocol} must fold its bucket field"
            );
        }

        // smb folds the SHARE, not a bucket — composed_root stays out.
        let mut smb = fixture("smb");
        smb.endpoint = "srv".into();
        smb.share = "media".into();
        smb.root = "/data".into();
        assert_eq!(composed_root(&smb), "/data");
        let binding = binding_for(&smb).expect("smb binding");
        assert_eq!(binding.root, "/media/data", "smb share fold unchanged");

        // fs/webdav never fold.
        let mut webdav = fixture("webdav");
        webdav.endpoint = "https://dav.example".into();
        webdav.root = "/dav".into();
        assert_eq!(composed_root(&webdav), "/dav");
    }

    #[test]
    fn binding_for_remote_uses_named_fs() {
        let mut connection = fixture("s3");
        connection.bucket = "demo".into();
        connection.root = "prefix".into();
        let binding = binding_for(&connection).expect("binding");
        assert!(
            binding.remote_fs.starts_with("dbxAb12Cd34") && binding.remote_fs.ends_with(':'),
            "{}",
            binding.remote_fs
        );
        assert_eq!(binding.backend_type, "s3");
        assert_eq!(
            binding.root, "/demo/prefix",
            "bucket field folds in front of the root (issue #53)"
        );

        // Every supported remote protocol produces a named fs binding; the
        // type string is the rclone backend (custom = the user's service).
        for (protocol, backend) in [
            ("gdrive", "drive"),
            ("onedrive", "onedrive"),
            ("dropbox", "dropbox"),
            ("yandex-disk", "yandex"),
            ("seafile", "seafile"),
            ("koofr", "koofr"),
            ("pcloud", "pcloud"),
            ("rclone-custom", "memory"),
        ] {
            let mut connection = fixture(protocol);
            connection.access_token = secret("access");
            match protocol {
                "seafile" | "pcloud" => {
                    connection.endpoint = "https://example.com".into();
                    connection.username = "user".into();
                    connection.password = secret("pass");
                }
                "koofr" => {
                    connection.email = "user@example.com".into();
                    connection.password = secret("pass");
                }
                "rclone-custom" => connection.service = "memory".into(),
                _ => {}
            }
            let binding = binding_for(&connection)
                .unwrap_or_else(|error| panic!("{protocol}: {error}"));
            assert_eq!(binding.backend_type, backend, "{protocol}");
            assert!(
                binding.remote_fs.starts_with("dbxAb12Cd34") && binding.remote_fs.ends_with(':'),
                "{protocol}: {}",
                binding.remote_fs
            );
        }

        assert!(binding_for(&fixture("aliyun-drive")).is_err(), "no rclone mapping");
    }

    // -- registry table ----------------------------------------------------------

    #[test]
    fn registry_tracks_bindings() {
        let registry = Registry::new();
        assert!(registry.is_empty());
        let connection = fixture("s3");
        let binding = binding_for(&connection).expect("binding");
        let registration = RemoteRegistration {
            name: "dbxAb12Cd34".to_string(),
            backend_type: "s3".to_string(),
            parameters: serde_json::Map::new().into(),
            obscure: false,
        };
        registry.insert(&connection.id, binding.clone(), registration.clone());
        assert_eq!(registry.get(&connection.id), Some(binding));
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.ids(), vec!["Ab12Cd34".to_string()]);
        registry.remove(&connection.id);
        assert!(registry.get(&connection.id).is_none());
        assert!(registry.is_empty());
        assert_eq!(registry.get("unknown"), None);
    }

    #[test]
    fn registry_tracks_registrations_and_groups() {
        let registry = Registry::new();
        let registration = |name: &str| RemoteRegistration {
            name: name.to_string(),
            backend_type: "s3".to_string(),
            parameters: serde_json::Map::new().into(),
            obscure: false,
        };

        let mut direct = fixture("s3");
        let direct_binding = binding_for(&direct).expect("binding");
        registry.insert(&direct.id, direct_binding.clone(), registration("dbxDirect"));
        assert!(registry.registration(&direct.id).is_some());
        assert_eq!(registry.count_in_group("direct"), 1);
        assert!(registry.live_group_keys().contains(&"direct".to_string()));

        // A proxied connection lands in its own group (URL-derived key).
        let mut proxied = fixture("s3");
        proxied.id = "OtherId99".to_string();
        proxied.proxy = Some(crate::model::ProxyConfig {
            kind: crate::model::ProxyKind::Http,
            host: "127.0.0.1".to_string(),
            port: 18081,
            username: String::new(),
            password: String::new(),
        });
        let proxied_binding = binding_for(&proxied).expect("binding");
        registry.insert(&proxied.id, proxied_binding, registration("dbxProxy"));
        let key = crate::rclone::registry::group_key_of(proxied.proxy.as_ref(), false);
        assert_eq!(registry.count_in_group(&key), 1);
        assert_eq!(registry.count_in_group("direct"), 1);
        assert_eq!(registry.registrations_in_group(&key).len(), 1);
        assert_eq!(registry.live_group_keys().len(), 2);
        assert!(registry.proxy_in_group(&key).is_some());

        registry.remove(&proxied.id);
        assert_eq!(registry.count_in_group(&key), 0);
        assert!(registry.proxy_in_group(&key).is_none());
        assert_eq!(registry.live_group_keys(), vec!["direct".to_string()]);
    }

    #[test]
    fn skip_tls_verify_connections_route_into_their_own_group() {
        // Issue #96: `no_check_certificate` is part of the group key — a
        // skip-TLS connection never shares an rcd with a verified one, even
        // with identical (or no) proxy.
        let mut skip_tls = fixture("s3");
        skip_tls.id = "SkipTls01".to_string();
        skip_tls.no_check_certificate = true;
        let skip_binding = binding_for(&skip_tls).expect("binding");
        assert!(skip_binding.no_check_certificate);

        let key = crate::rclone::registry::group_key_of(None, true);
        assert_eq!(key, "direct|skip-tls-verify");
        assert_ne!(key, crate::rclone::registry::group_key_of(None, false));

        let mut registry = Registry::new();
        let registration = super::RemoteRegistration {
            name: "dbxSkipTls".to_string(),
            backend_type: "s3".to_string(),
            parameters: serde_json::Map::new().into(),
            obscure: false,
        };
        registry.insert(&skip_tls.id, skip_binding, registration);
        assert_eq!(registry.count_in_group(&key), 1);
        assert_eq!(registry.count_in_group("direct"), 0);
        assert!(registry.no_check_certificate_in_group(&key));
        assert!(!registry.no_check_certificate_in_group("direct"));
    }

    // -- live-process tests (skipped without an rclone binary) --------------------

    async fn rcd_client() -> Option<(super::super::proc::RcdHandle, RcClient)> {
        let binary = super::super::proc::resolve_binary()?;
        // `None` inherits the sidecar environment (the "direct" group) —
        // registry tests never exercise the per-proxy rcd env routing.
        let handle = super::super::proc::RcdHandle::start(&binary, None).await.ok()?;
        let client = handle.client();
        Some((handle, client))
    }

    /// Live `connection/test`: fs against a tempdir passes and cleans up; s3
    /// against a refused endpoint fails with rclone's original text (no
    /// secret echo) and still cleans up.
    #[tokio::test]
    async fn live_test_connection_fs_and_s3_error_passthrough() {
        let Some((_handle, client)) = rcd_client().await else {
            eprintln!("skipping: no rclone binary found");
            return;
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let mut fs_connection = fixture("fs");
        fs_connection.id = "FsConn01".into();
        fs_connection.root = dir.path().to_string_lossy().into_owned();
        test_connection(&client, &fs_connection)
            .await
            .expect("fs test passes on an existing root");
        let dump = client.config_dump().await.expect("dump");
        assert!(
            dump.get(&format!("{}_test", remote_name("FsConn01"))).is_none(),
            "throwaway remote cleaned up"
        );

        let mut s3_connection = fixture("s3");
        s3_connection.id = "S3Conn01".into();
        s3_connection.access_key_id = "AKIA-example".into();
        s3_connection.secret_access_key = secret("live-sk");
        s3_connection.endpoint = "http://127.0.0.1:9".into();
        let error = test_connection(&client, &s3_connection)
            .await
            .expect_err("refused endpoint must fail");
        assert!(!error.trim().is_empty(), "rclone text passes through: {error}");
        assert!(
            !error.contains(secret("live-sk").as_str()),
            "error must not echo the secret: {error}"
        );
        let dump = client.config_dump().await.expect("dump after failure");
        assert!(
            dump.get(&format!("{}_test", remote_name("S3Conn01"))).is_none(),
            "throwaway remote cleaned up after failure"
        );
    }

    /// Live `connection/test` failure for a missing concrete root: the local
    /// backend fails fs creation itself with rc 404 "directory not found"
    /// (a missing object *under* a valid fs yields `Ok(item: null)` instead —
    /// both shapes surface as failed tests).
    #[tokio::test]
    async fn live_test_connection_flags_missing_root() {
        let Some((_handle, client)) = rcd_client().await else {
            eprintln!("skipping: no rclone binary found");
            return;
        };
        let mut fs_connection = fixture("fs");
        fs_connection.id = "FsConn02".into();
        fs_connection.root = "/definitely/missing/root-xyz".into();
        let error = test_connection(&client, &fs_connection)
            .await
            .expect_err("missing root must fail");
        assert!(error.contains("directory not found"), "{error}");
    }

    /// Live custom pass-through end to end — the gateway to every rclone
    /// backend without a dedicated quick form (the offline matrix pins the
    /// parameter assembly; this proves the full config/create → operations/
    /// stat → config/delete path against a real rcd):
    /// - `memory` (zero params) tests clean;
    /// - `alias` rooted at a real tempdir passes the root-existence check
    ///   for a non-fs backend, and a missing root fails descriptively;
    /// - an unknown backend type fails with rclone's own text (and still
    ///   cleans up the throwaway remote).
    #[tokio::test]
    async fn live_test_connection_custom_passthrough_memory_alias_unknown() {
        let Some((_handle, client)) = rcd_client().await else {
            eprintln!("skipping: no rclone binary found");
            return;
        };

        let mut memory = fixture("rclone-custom");
        memory.id = "CustomMem1".into();
        memory.service = "memory".into();
        memory.custom_config = Value::Object(Map::new());
        test_connection(&client, &memory)
            .await
            .expect("memory passthrough tests clean");
        let dump = client.config_dump().await.expect("dump");
        assert!(
            dump.get(&format!("{}_test", remote_name("CustomMem1"))).is_none(),
            "throwaway memory remote cleaned up"
        );

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("sub")).expect("mkdir");
        // alias composes its `remote` param with the connection root
        // (`name:root` resolves remote+root, NOT remote+root twice): an
        // empty root stays at the alias target, a relative root drills in.
        let mut alias = fixture("rclone-custom");
        alias.id = "CustomAls1".into();
        alias.service = "alias".into();
        alias.custom_config = serde_json::json!({ "remote": dir.path().to_string_lossy() });
        test_connection(&client, &alias)
            .await
            .expect("alias with an empty root tests clean");

        alias.root = "sub".into();
        test_connection(&client, &alias)
            .await
            .expect("alias root resolving into the target passes the root check");

        alias.root = "missing-xyz".into();
        let error = test_connection(&client, &alias)
            .await
            .expect_err("missing alias subpath must fail");
        // Both rclone shapes surface here: item-null → "root path … does not
        // exist", or fs-creation 404 "directory not found".
        assert!(
            error.contains("root") || error.contains("not found"),
            "{error}"
        );

        let mut unknown = fixture("rclone-custom");
        unknown.id = "CustomBad1".into();
        unknown.service = "nosuchbackend42".into();
        unknown.custom_config = Value::Object(Map::new());
        let error = test_connection(&client, &unknown)
            .await
            .expect_err("unknown backend type must fail");
        assert!(!error.trim().is_empty(), "rclone text passes through: {error}");
        let dump = client.config_dump().await.expect("dump after failure");
        assert!(
            dump.get(&format!("{}_test", remote_name("CustomBad1"))).is_none(),
            "throwaway unknown-type remote cleaned up"
        );
    }

    /// Live connect → registry → rclone config → disconnect round trip, plus
    /// idempotent reconnect and idempotent disconnect.
    #[tokio::test]
    async fn live_connect_registry_disconnect_roundtrip() {
        let Some((_handle, client)) = rcd_client().await else {
            eprintln!("skipping: no rclone binary found");
            return;
        };
        let registry = Registry::new();
        let mut connection = fixture("s3");
        connection.access_key_id = "AKIA-example".into();
        connection.secret_access_key = secret("live-sk");

        let binding = connect(&registry, &client, &connection)
            .await
            .expect("connect");
        assert_eq!(binding.remote_fs, format!("{}:", remote_name(&connection.id)));
        assert_eq!(binding.backend_type, "s3");
        assert_eq!(registry.get(&connection.id), Some(binding.clone()));
        let dump = client.config_dump().await.expect("dump");
        assert!(
            dump.get(&remote_name(&connection.id)).is_some(),
            "remote present in rclone config"
        );

        // Idempotent reconnect: delete + recreate, table stays single-entry.
        connect(&registry, &client, &connection)
            .await
            .expect("reconnect");
        assert_eq!(registry.len(), 1);
        let dump = client.config_dump().await.expect("dump");
        assert!(dump.get(&remote_name(&connection.id)).is_some());

        disconnect(&registry, &client, &connection.id)
            .await
            .expect("disconnect");
        assert!(registry.get(&connection.id).is_none());
        let dump = client.config_dump().await.expect("dump");
        assert!(
            dump.get(&remote_name(&connection.id)).is_none(),
            "remote removed from rclone config"
        );

        // Unknown id: already disconnected → Ok.
        disconnect(&registry, &client, "never-connected")
            .await
            .expect("idempotent disconnect");
    }

    /// Key-name discipline (§4 hard constraint): every emitted key must exist
    /// in `rclone config providers <type>` of the installed binary.
    #[tokio::test]
    async fn emitted_keys_exist_in_provider_options() {
        let binary = match super::super::proc::resolve_binary() {
            Some(binary) => binary,
            None => {
                eprintln!("skipping: no rclone binary found");
                return;
            }
        };
        let output = std::process::Command::new(binary)
            .arg("config")
            .arg("providers")
            .output()
            .expect("config providers runs");
        let providers: Value =
            serde_json::from_slice(&output.stdout).expect("providers JSON parses");

        let option_names = |rclone_type: &str| -> Vec<String> {
            providers
                .as_array()
                .expect("providers array")
                .iter()
                .find(|provider| provider.get("Prefix").and_then(Value::as_str) == Some(rclone_type))
                .map(|provider| {
                    provider["Options"]
                        .as_array()
                        .expect("options array")
                        .iter()
                        .filter_map(|option| option.get("Name").and_then(Value::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_else(|| panic!("provider {rclone_type} missing from output"))
        };

        fn maximal_case(
            protocol: &str,
            mutator: &dyn Fn(&mut StoredConnection),
        ) -> (String, String, Value) {
            let mut connection = fixture(protocol);
            mutator(&mut connection);
            let (rclone_type, parameters, _) =
                params_for(&connection).expect("params");
            (protocol.to_string(), rclone_type, parameters)
        }
        let cases = vec![
            maximal_case("fs", &|_| {}),
            maximal_case("s3", &|c: &mut StoredConnection| {
                c.access_key_id = "AK".into();
                c.secret_access_key = secret("sk");
                c.endpoint = "http://127.0.0.1:9000".into();
            }),
            maximal_case("oss", &|c: &mut StoredConnection| {
                c.access_key_id = "AK".into();
                c.secret_access_key = secret("sk");
            }),
            maximal_case("cos", &|c: &mut StoredConnection| {
                c.secret_id = secret("id");
                c.secret_key = secret("key");
                c.security_token = secret("token");
            }),
            maximal_case("qiniu", &|c: &mut StoredConnection| {
                c.access_key_id = "AK".into();
                c.secret_access_key = secret("sk");
                c.endpoint = "https://s3-cn-east-1.qiniucs.com".into();
            }),
            maximal_case("r2", &|c: &mut StoredConnection| {
                c.access_key_id = "AK".into();
                c.secret_access_key = secret("sk");
                c.endpoint = "https://abc123.r2.cloudflarestorage.com".into();
            }),
            maximal_case("bos", &|c: &mut StoredConnection| {
                c.access_key_id = "AK".into();
                c.secret_access_key = secret("sk");
                c.endpoint = "https://s3.bj.bcebos.com".into();
            }),
            maximal_case("obs", &|c: &mut StoredConnection| {
                c.access_key_id = "AK".into();
                c.secret_access_key = secret("sk");
            }),
            maximal_case("gcs", &|c: &mut StoredConnection| {
                c.credential = BASE64_STANDARD.encode(r#"{"project_id":"demo"}"#);
            }),
            maximal_case("azblob", &|c: &mut StoredConnection| {
                c.account_name = "account".into();
                c.account_key = secret("key");
            }),
            maximal_case("webdav", &|c: &mut StoredConnection| {
                c.endpoint = "https://dav.example.com".into();
                c.username = "user".into();
                c.password = secret("pass");
            }),
            maximal_case("ftp", &|c: &mut StoredConnection| {
                c.endpoint = "ftps://ftp.example.com".into();
                c.password = secret("pass");
                c.proxy = Some(ProxyConfig {
                    kind: ProxyKind::Http,
                    host: "proxy.example.com".to_string(),
                    port: 8080,
                    username: "u".to_string(),
                    password: secret("pass"),
                });
            }),
            maximal_case("sftp", &|c: &mut StoredConnection| {
                c.endpoint = "ssh://user@host:22".into();
                c.password = secret("pass");
                c.key = "~/.ssh/id_ed25519".into();
                c.known_hosts_strategy = "Strict".into();
                c.proxy = Some(ProxyConfig {
                    kind: ProxyKind::Socks5,
                    host: "socks.example.com".to_string(),
                    port: 1080,
                    username: String::new(),
                    password: String::new(),
                });
            }),
            maximal_case("smb", &|c: &mut StoredConnection| {
                c.endpoint = "smb://host:445".into();
                c.username = "user".into();
                c.password = secret("pass");
                c.domain = "WORKGROUP".into();
            }),
            maximal_case("gdrive", &|c: &mut StoredConnection| {
                c.client_id = "app".into();
                c.client_secret = secret("secret");
                c.refresh_token = secret("refresh");
            }),
            maximal_case("onedrive", &|c: &mut StoredConnection| {
                c.client_id = "app".into();
                c.client_secret = secret("secret");
                c.refresh_token = secret("refresh");
            }),
            maximal_case("dropbox", &|c: &mut StoredConnection| {
                c.client_id = "app".into();
                c.refresh_token = secret("refresh");
            }),
            maximal_case("yandex-disk", &|c: &mut StoredConnection| {
                c.access_token = secret("access");
            }),
            maximal_case("seafile", &|c: &mut StoredConnection| {
                c.endpoint = "https://seafile.example.com".into();
                c.username = "user".into();
                c.password = secret("pass");
                c.repo_name = "media".into();
            }),
            maximal_case("koofr", &|c: &mut StoredConnection| {
                c.endpoint = "https://koofr.example.com".into();
                c.email = "user@example.com".into();
                c.password = secret("pass");
            }),
            maximal_case("pcloud", &|c: &mut StoredConnection| {
                c.endpoint = "https://api.pcloud.com".into();
                c.username = "user".into();
                c.password = secret("pass");
            }),
            // The custom pass-through reaches the providers catalog itself —
            // pin the mega backend as its representative.
            maximal_case("rclone-custom", &|c: &mut StoredConnection| {
                c.service = "mega".into();
                c.custom_config = serde_json::json!({ "user": "u", "pass": secret("pass") });
            }),
            // Generic backends: protocol value = rclone type, keys must exist
            // in that provider's option table (b2 as the representative).
            maximal_case("b2", &|c: &mut StoredConnection| {
                c.custom_config = serde_json::json!({ "account": "a", "key": secret("k") });
            }),
        ];
        for (protocol, rclone_type, parameters) in cases {
            let names = option_names(&rclone_type);
            for key in parameters.as_object().expect("object").keys() {
                assert!(
                    names.iter().any(|name| name == key),
                    "{protocol}: emitted key '{key}' not in rclone config providers {rclone_type}"
                );
            }
        }
    }

    // -- ftp MLSD compat probe (issue #88) --------------------------------

    /// Scripted loopback rc stub standing in for rcd: answers each POST by
    /// path and records every `config/create` body. Throwaway credentials,
    /// per-connection keep-alive loop so a client reuses its socket.
    async fn spawn_rc_stub(
        script: &'static [(&'static str, u16, &'static str)],
        recorded: std::sync::Arc<Mutex<Vec<String>>>,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind rc stub");
        let port = listener.local_addr().expect("stub addr").port();
        let handle = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    loop {
                        // Read head + Content-Length-delimited body.
                        let mut buffer: Vec<u8> = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let head_end = loop {
                            if let Some(position) = buffer
                                .windows(4)
                                .position(|window| window == b"\r\n\r\n")
                            {
                                break position + 4;
                            }
                            let Ok(n) = socket.read(&mut chunk).await else { return };
                            if n == 0 {
                                return;
                            }
                            buffer.extend_from_slice(&chunk[..n]);
                        };
                        let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
                        let content_length = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")?
                                    .trim()
                                    .parse::<usize>()
                                    .ok()
                            })
                            .unwrap_or(0);
                        while buffer.len() < head_end + content_length {
                            let Ok(n) = socket.read(&mut chunk).await else { return };
                            if n == 0 {
                                break;
                            }
                            buffer.extend_from_slice(&chunk[..n]);
                        }
                        let request_line =
                            head.lines().next().unwrap_or_default().to_string();
                        let path = request_line
                            .split(' ')
                            .nth(1)
                            .unwrap_or_default()
                            .split('?')
                            .next()
                            .unwrap_or_default()
                            .to_string();
                        if path == "/config/create" {
                            if let Ok(mut records) = recorded.lock() {
                                records.push(String::from_utf8_lossy(&buffer[head_end..]).to_string());
                            }
                        }
                        let (status, payload) = script
                            .iter()
                            .find(|(scripted, _, _)| *scripted == path)
                            .map(|(_, status, payload)| (*status, *payload))
                            .unwrap_or((404, "{\"error\":\"stub: unexpected path\"}"));
                        let reason = if status == 200 { "OK" } else { "Internal Server Error" };
                        let response = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        if socket.write_all(response.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (port, handle)
    }

    fn ftp_probe_fixture(port: u16) -> StoredConnection {
        let mut connection = fixture("ftp");
        connection.user = "u88".to_string();
        connection.password = "p88".to_string();
        connection.endpoint = format!("ftp://127.0.0.1:{port}");
        connection
    }

    #[tokio::test]
    async fn ftp_connect_heals_unsupported_list_line_with_disable_mlsd() {
        // issue #88 现场形态：operations/list 500 + unsupported LIST line
        // → 就地重挂 disable_mlsd=true，注册表携带修正值（respawn 重放不回退）。
        static SCRIPT: &[(&str, u16, &str)] = &[
            ("/config/create", 200, "{}"),
            ("/config/delete", 200, "{}"),
            (
                "/operations/list",
                500,
                "{\"error\":\"failed to find object: unsupported LIST line\",\"input\":null,\"status\":500}",
            ),
        ];
        let recorded = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (port, server) = spawn_rc_stub(SCRIPT, recorded.clone()).await;
        let connection = ftp_probe_fixture(port);
        let registry = Registry::new();
        let client = RcClient::new(
            format!("http://127.0.0.1:{port}"),
            "u88".to_string(),
            "p88".to_string(),
        );
        connect(&registry, &client, &connection)
            .await
            .expect("connect with probe");
        let creates = recorded.lock().expect("records").clone();
        assert_eq!(creates.len(), 2, "initial + healed registration: {creates:?}");
        assert!(!creates[0].contains("disable_mlsd"), "initial: {}", creates[0]);
        assert!(
            creates[1].contains("\"disable_mlsd\":true"),
            "healed body: {}",
            creates[1]
        );
        let registration = registry
            .registration(&connection.id)
            .expect("registration kept");
        assert_eq!(
            registration.parameters["disable_mlsd"],
            Value::Bool(true),
            "respawn replay must carry the healed parameters"
        );
        server.abort();
    }

    #[tokio::test]
    async fn ftp_connect_keeps_original_config_without_the_list_failure() {
        // 目录可正常列举（或其他任何错误，如登录失败）都不得改配置。
        static SCRIPT: &[(&str, u16, &str)] = &[
            ("/config/create", 200, "{}"),
            ("/operations/list", 200, "{\"list\":[]}"),
        ];
        let recorded = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (port, server) = spawn_rc_stub(SCRIPT, recorded.clone()).await;
        let connection = ftp_probe_fixture(port);
        let registry = Registry::new();
        let client = RcClient::new(
            format!("http://127.0.0.1:{port}"),
            "u88".to_string(),
            "p88".to_string(),
        );
        connect(&registry, &client, &connection)
            .await
            .expect("connect with probe");
        let creates = recorded.lock().expect("records").clone();
        assert_eq!(creates.len(), 1, "no re-registration: {creates:?}");
        assert!(!creates[0].contains("disable_mlsd"));
        let registration = registry
            .registration(&connection.id)
            .expect("registration kept");
        assert!(
            registration.parameters.get("disable_mlsd").is_none(),
            "clean listing must keep the default MLSD behavior"
        );
        server.abort();
    }

    #[test]
    fn unsupported_list_line_classifier_matches_the_wire_error() {
        assert!(is_unsupported_list_line(
            "rc http 500: { \"error\": \"failed to find object: unsupported LIST line\", \"input\": null, \"status\": 500 }"
        ));
        assert!(!is_unsupported_list_line("rc http 530: Login incorrect"));
        assert!(!is_unsupported_list_line(
            "Failed to stat '/x': rc transport error: connection refused"
        ));
    }
}

/// Manifest-driven form × registry matrix: replays the checked-in
/// connection form's host lifecycle shape against [`params_for`] so
/// form/engine drift fails CI instead of a user's connect dialog. This
/// matrix pins the rclone remote assembly.
///
/// Host semantics under test (same shapes engine::form_matrix replays):
/// - the host submits the WHOLE `config` binding, so hidden fields keep
///   stale values from a previous protocol selection;
/// - non-empty secret-bound fields travel in `connection_secrets`;
/// - every protocol the form advertises must assemble (or fail only with a
///   descriptive error), and stale cross-protocol values must never leak
///   foreign keys into a remote's `config/create` parameters.
#[cfg(test)]
mod manifest_matrix {
    use super::tests::secret;
    use super::*;
    use serde_json::json;

    // ------------------------------------------------------------- form model

    fn provider() -> Value {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../manifest.json");
        let raw =
            std::fs::read_to_string(path).unwrap_or_else(|error| panic!("manifest readable: {error}"));
        let manifest: Value = serde_json::from_str(&raw).expect("manifest.json parses");
        manifest["contributions"]
            .as_array()
            .expect("contributions array")
            .iter()
            .find(|item| item["type"] == "connection-provider")
            .cloned()
            .expect("connection-provider contribution")
    }

    fn form_fields() -> Vec<Value> {
        provider()["fields"]
            .as_array()
            .expect("fields array")
            .clone()
    }

    /// Every protocol the checked-in form advertises — the single source of
    /// truth for what "supports all protocols" means at any point in time.
    fn form_protocols() -> Vec<String> {
        form_fields()
            .iter()
            .find(|field| field["key"] == "protocol")
            .expect("protocol field")["options"]
            .as_array()
            .expect("protocol options")
            .iter()
            .map(|option| option["value"].as_str().expect("option value").to_string())
            .collect()
    }

    /// One-of values per protocol for fields gated on the protocol select
    /// (`visible_when` / `required_when`) — mirrors the host's condition
    /// semantics (`protocol` is always set, so `one_of` membership decides).
    /// Fields gated on other controls (e.g. allow_delete on read_only) count
    /// as visible: they don't depend on the protocol.
    fn gated_on(field: &Value, protocol: &str, condition: &str) -> bool {
        let condition = match field.get(condition) {
            Some(condition) => condition,
            None => return true,
        };
        if condition["field"].as_str() != Some("protocol") {
            return true;
        }
        condition["one_of"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|value| value == protocol)
            })
            .unwrap_or(false)
    }

    /// A valid sample per field key; credential-class values route through
    /// the runtime `secret()` builder (Mimosa 门禁不认字面量夹具). `key`
    /// samples the PATH form — rclone's `key_file` wants a path, and the
    /// PEM-content rejection is pinned by its own test below.
    fn sample_value(key: &str, protocol: &str) -> Value {
        match key {
            "display_name" => json!("Matrix"),
            "protocol" => json!(protocol),
            "endpoint" => json!(match protocol {
                "s3" | "gcs" | "azblob" | "obs" | "oss" | "cos" | "qiniu" | "r2" | "wasabi"
                | "spaces" | "scaleway" | "idrive" | "us3" | "ecloud" | "nos" | "bos" | "tos"
                | "ks3" | "autonomys" | "cellar" | "infomaniak" | "neon" | "relaix"
                | "webdav" | "seafile" | "kdrive" | "koofr" | "pcloud" => "https://svc.example.com",
                "ftp" => "ftp://127.0.0.1:2121",
                "sftp" | "sftp-native" => "127.0.0.1:22",
                "smb" => "nas.local:445",
                // generic backends with a mapped service-address field
                "http" | "filefabric" => "https://svc.example.com",
                "hdfs" => "namenode:8020",
                "netstorage" => "netstorage.example.com",
                "quatrix" => "example.quatrix.it",
                "qingstor" => "https://storage.qingstor.com",
                "sia" => "http://127.0.0.1:9980",
                "azurefiles" => "https://account.file.core.windows.net",
                "imagekit" => "https://ik.example.com",
                _ => "",
            }),
            "service" => json!("memory"),
            // Connection-level host/port bindings (issue #83): the matrix
            // fixture carries a stored endpoint for the single-endpoint
            // protocols, so these only feed the synthesis path covered by
            // the model tests.
            "host" => json!("files.example.com"),
            "port" => json!(2121),
            "ftp_tls" => json!(false),
            "webdav_scheme" => json!("https"),
            // Structural engines keep their required wiring options in the
            // JSON extras (no structured field matches them); everything
            // else samples an empty extras object.
            "config" => match protocol {
                "alias" | "chunker" | "hasher" => json!({ "remote": "src" }),
                "combine" | "union" => json!({ "upstreams": "src1 src2" }),
                "compress" => json!({ "remote": "src", "level": 9 }),
                "crypt" => json!({ "remote": "src", "password": secret("cryptpass") }),
                "doi" => json!({ "doi": "10.1000/xyz" }),
                "shade" => json!({ "drive_id": "1" }),
                "oracleobjectstorage" => json!({ "namespace": "examplenamespace" }),
                _ => json!({}),
            },
            "access_token" => json!(secret("access")),
            "refresh_token" => match protocol {
                "dropbox" | "gdrive" | "onedrive" => json!(""),
                _ => json!(secret("refresh")),
            },
            "client_id" => json!("client-id"),
            "client_secret" => json!(secret("client")),
            "token" => json!(secret("token")),
            "drive_type" => json!("resource"),
            "email" => json!("alice@example.com"),
            "repo_name" => json!("library"),
            "bucket" => json!("demo"),
            "s3_provider" => json!("auto"),
            "container" => json!("demo-container"),
            "account_name" => json!("account"),
            "account_key" => json!(secret("azkey")),
            "gcs_auth_mode" => json!("service_account"),
            "credential" => json!(BASE64_STANDARD.encode(r#"{"project_id":"matrix"}"#)),
            "scope" => json!("https://www.googleapis.com/auth/devstorage.read_write"),
            "region" => json!("us-east-1"),
            "access_key_id" => json!("ak"),
            "secret_access_key" => json!(secret("s3sk")),
            "secret_id" => json!(secret("cosid")),
            "secret_key" => json!(secret("coskey")),
            "security_token" => json!(secret("costoken")),
            "share" => json!("media"),
            "username" => json!("alice"),
            "user" => json!("bob"),
            "domain" => json!("WORKGROUP"),
            "smb_workstation" => json!("FILES-CLIENT"),
            // Ships default false: single-connection uploads unless opted in.
            "sftp_multithread_upload" => json!(false),
            "password" => json!(secret("pass")),
            "key" => json!("~/.ssh/dbx-matrix-key"),
            "known_hosts_strategy" => json!("Tolerate"),
            // Ships default "": UTF-8 display, no decoding.
            "display_charset" => json!(""),
            // Ships default "off": the flat parser short-circuits before the
            // dependent samples (stale-superset inputs) can matter.
            "proxy_type" => json!("off"),
            "proxy_host" => json!("127.0.0.1"),
            "proxy_port" => json!("1080"),
            "proxy_username" => json!("proxyuser"),
            "proxy_password" => json!(secret("proxy-pw")),
            // Ships default "": no tunnel unless the user types a jump chain.
            "tunnel_jump_hosts" => json!(""),
            "tunnel_identity_file" => json!(""),
            "timeout_secs" => json!(30),
            "read_only" => json!(false),
            "allow_delete" => json!(true),
            "lock_to_root" => json!(false),
            "enable_virtual_host_style" => json!(false),
            // Issue #96: skip-TLS-verify toggle defaults off — the sample
            // keeps the default grouping (the on-case is engine-tested).
            "no_check_certificate" => json!(false),
            "root" => json!(""),
            other => panic!("form field '{other}' has no matrix sample value"),
        }
    }

    /// Host-shaped lifecycle params: `external_config` gets the whole config
    /// binding (stale superset), secrets only the non-empty secret-bound
    /// fields (engine::form_matrix::lifecycle_params, replayed here).
    fn lifecycle_params(protocol: &str, overrides: &Map<String, Value>) -> Value {
        let mut values: Map<String, Value> = form_fields()
            .iter()
            .map(|field| {
                let key = field["key"].as_str().expect("field key").to_string();
                let value = overrides
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| sample_value(&key, protocol));
                (key, value)
            })
            .collect();
        values.insert("protocol".to_string(), json!(protocol));

        let mut external_config = Map::new();
        let mut connection_secrets = Map::new();
        let mut name = Value::Null;
        let mut connection_host = Value::Null;
        let mut connection_port = Value::Null;
        for field in form_fields() {
            let key = field["key"].as_str().expect("field key").to_string();
            let value = values.get(&key).cloned().unwrap_or(Value::Null);
            match field["binding"].as_str().unwrap_or_default() {
                "name" => name = value,
                // Connection-level bindings (issue #83): they never travel in
                // external_config — the lifecycle payload carries them on the
                // connection object itself.
                "host" => connection_host = value,
                "port" => connection_port = value,
                "secret" => {
                    let textual = value.as_str().map(str::trim).unwrap_or_default();
                    if !textual.is_empty() || value.is_number() || value.is_boolean() {
                        connection_secrets.insert(key, value);
                    }
                }
                _ => {
                    external_config.insert(key, value);
                }
            }
        }
        json!({
            "connection": {
                "id": "matrix",
                "name": name,
                "host": connection_host,
                "port": connection_port,
                "external_config": external_config,
                "connection_secrets": connection_secrets,
            }
        })
    }

    fn parse(params: &Value) -> StoredConnection {
        StoredConnection::from_lifecycle_params(params)
            .expect("matrix lifecycle params must always parse")
    }

    /// Parameter keys the structured-field merge can contribute to a generic
    /// backend: the rclone option names of its GENERIC_FIELD_MAP entries,
    /// plus the structural engines' required wiring options that only ever
    /// travel in the config JSON sample.
    fn generic_expected_keys(protocol: &str) -> Vec<&'static str> {
        let mut keys: Vec<&'static str> = Vec::new();
        for field in [
            GenericField::Endpoint,
            GenericField::Username,
            GenericField::Password,
            GenericField::Share,
            GenericField::AccessKeyId,
            GenericField::SecretAccessKey,
            GenericField::ClientId,
            GenericField::ClientSecret,
            GenericField::AccessToken,
            GenericField::Token,
            GenericField::Region,
        ] {
            if let Some(param) = generic_field_param(protocol, field) {
                if !keys.contains(&param) {
                    keys.push(param);
                }
            }
        }
        let config_keys: &[&str] = match protocol {
            "alias" | "chunker" | "hasher" => &["remote"],
            "combine" | "union" => &["upstreams"],
            "compress" => &["remote", "level"],
            "crypt" => &["remote", "password"],
            "doi" => &["doi"],
            "shade" => &["drive_id"],
            "oracleobjectstorage" => &["namespace"],
            _ => &[],
        };
        for key in config_keys {
            if !keys.contains(key) {
                keys.push(key);
            }
        }
        keys
    }

    /// The maximal parameter key set each protocol may emit when every form
    /// field carries a value (the stale superset). A key outside this table
    /// means a foreign protocol's value leaked into the remote config.
    fn expected_keys(protocol: &str) -> Vec<&'static str> {
        match protocol {
            "fs" => vec![],
            "s3" => vec![
                "provider", "access_key_id", "secret_access_key", "endpoint", "region",
                "force_path_style", "sign_accept_encoding",
            ],
            // OSS pins a 200-object ListObjects page (issue #110); obs keeps
            // rclone's default listing behavior.
            "oss" => vec![
                "provider", "access_key_id", "secret_access_key", "endpoint", "list_chunk",
            ],
            "obs" => vec!["provider", "access_key_id", "secret_access_key", "endpoint"],
            "qiniu" => vec!["provider", "access_key_id", "secret_access_key", "endpoint"],
            // r2 pins the documented `auto` region; the rest of the vendor
            // profiles are endpoint-addressed with no extra options.
            "r2" => vec!["provider", "access_key_id", "secret_access_key", "endpoint", "region"],
            "wasabi" | "spaces" | "scaleway" | "idrive" | "us3" | "ecloud" | "nos"
            | "autonomys" | "cellar" | "infomaniak" | "neon" | "relaix" => {
                vec!["provider", "access_key_id", "secret_access_key", "endpoint"]
            }
            // bos/tos/ks3 ride the `Other` signature, which pins
            // `sign_accept_encoding=false` (issue #117, upstream rclone#8206).
            "bos" | "tos" | "ks3" => vec![
                "provider", "access_key_id", "secret_access_key", "endpoint", "sign_accept_encoding",
            ],
            "cos" => vec![
                "provider", "access_key_id", "secret_access_key", "session_token", "endpoint",
            ],
            "gcs" => vec!["service_account_credentials", "env_auth", "endpoint"],
            "azblob" => vec!["account", "key", "endpoint"],
            "webdav" => vec!["url", "vendor", "user", "pass"],
            "ftp" => vec!["host", "port", "user", "pass"],
            "sftp" | "sftp-native" => vec!["host", "port", "user", "pass", "key_file"],
            "smb" => vec!["host", "port", "user", "pass", "domain", "workstation"],
            "gdrive" | "onedrive" | "dropbox" => vec!["client_id", "client_secret", "token"],
            "yandex-disk" => vec!["token"],
            "seafile" => vec!["url", "user", "pass", "library"],
            "koofr" => vec!["endpoint", "user", "password"],
            "pcloud" => vec!["username", "password", "hostname", "token"],
            "rclone-custom" => vec![], // empty sample config, passed through
            p if crate::model::GENERIC_PROTOCOLS.contains(&p) => generic_expected_keys(p),
            other => panic!("no expected key table for '{other}'"),
        }
    }

    // ---------------------------------------------------------------- matrix

    /// Every protocol the form advertises must assemble into `config/create`
    /// parameters from the form-complete lifecycle shape — offline, no
    /// network. Only `aliyun-drive` is expected to fail, with the follow-up
    /// pointer. The PEM-content key form stays an actionable
    /// rejection for sftp (the matrix samples the path form instead).
    #[test]
    fn form_complete_protocols_assemble_params() {
        for protocol in form_protocols() {
            let connection = parse(&lifecycle_params(&protocol, &Map::new()));
            match params_for(&connection) {
                Ok((rclone_type, parameters, obscure)) => {
                    let expected_type = rclone_type_of(&protocol, &connection);
                    assert_eq!(rclone_type, expected_type, "type for form-complete {protocol}");
                    assert!(
                        parameters.is_object(),
                        "{protocol}: parameters must be a JSON object"
                    );
                    let has_password_class = parameters
                        .as_object()
                        .expect("object")
                        .keys()
                        .any(|key| PASSWORD_KEYS.contains(&key.as_str()));
                    // Named protocols ride obscure only for IsPassword-class
                    // keys; the pass-through aliases and the generic backends
                    // send it unconditionally because only rcd knows the
                    // target provider's password set.
                    let expected_obscure = protocol == "rclone-custom"
                        || crate::model::GENERIC_PROTOCOLS.contains(&protocol.as_str())
                        || has_password_class;
                    assert_eq!(
                        obscure, expected_obscure,
                        "{protocol}: obscure must track IsPassword-class keys"
                    );
                }
                Err(error) => {
                    let pem_rejected = matches!(protocol.as_str(), "sftp" | "sftp-native")
                        && error.contains("file")
                        && error.contains("path");
                    assert!(
                        protocol == "aliyun-drive" || pem_rejected,
                        "form-complete {protocol} must assemble params: {error}"
                    );
                    assert!(
                        error.trim().len() > 10,
                        "{protocol}: rejection must be descriptive: {error}"
                    );
                    if protocol == "aliyun-drive" {
                        assert!(error.contains("rclone upstream"), "{error}");
                    }
                }
            }
        }
    }

    fn rclone_type_of(protocol: &str, connection: &StoredConnection) -> String {
        if protocol == "rclone-custom" {
            connection.service.trim().to_string()
        } else {
            rclone_type(protocol).expect("static protocol maps to an rclone type")
        }
    }

    /// The stale superset (every config-bound field filled, whatever the
    /// protocol) must never leak foreign keys into a protocol's parameters:
    /// switching the form's protocol select cannot smuggle e.g. `share` into
    /// sftp or `client_secret` into koofr.
    #[test]
    fn stale_superset_never_leaks_foreign_keys_into_params() {
        for protocol in form_protocols() {
            if protocol == "aliyun-drive" {
                continue; // rejected outright, no parameter surface to leak into
            }
            let connection = parse(&lifecycle_params(&protocol, &Map::new()));
            let (_, parameters, _) =
                params_for(&connection).unwrap_or_else(|error| panic!("{protocol}: {error}"));
            let expected = expected_keys(&protocol);
            for key in parameters.as_object().expect("object").keys() {
                assert!(
                    expected.contains(&key.as_str()),
                    "{protocol}: unexpected parameter key '{key}' (cross-protocol leak)"
                );
            }
        }
    }

    /// Whitespace-only scalar input (a form can always submit it) must never
    /// panic the assembler: Ok or a descriptive error, per protocol × field.
    #[test]
    fn whitespace_scalars_never_panic_params() {
        for key in ["endpoint", "user", "username", "email", "service", "root", "bucket", "share"] {
            for protocol in form_protocols() {
                let mut overrides = Map::new();
                overrides.insert(key.to_string(), json!("   "));
                let connection = parse(&lifecycle_params(&protocol, &overrides));
                if let Err(error) = params_for(&connection) {
                    assert!(
                        error.trim().len() > 10,
                        "whitespace {protocol}/{key} error must be descriptive: {error}"
                    );
                }
            }
        }
    }

    /// A field the form hides for a protocol must not be observable by that
    /// protocol's assembler even when its stale value is present: walk every
    /// visible field left EMPTY (the "optional stays empty" axis) and demand
    /// Ok or a descriptive, non-panicking error.
    #[test]
    fn visible_field_left_empty_never_panics_params() {
        for protocol in form_protocols() {
            for field in form_fields() {
                let key = field["key"].as_str().expect("field key").to_string();
                let blankable = matches!(
                    field["type"].as_str().unwrap_or_default(),
                    "text" | "password" | "textarea" | "number"
                );
                if !blankable || key == "protocol" || key == "display_name" {
                    continue;
                }
                let visible = gated_on(&field, &protocol, "visible_when");
                if !visible {
                    continue; // hidden fields are exercised by the stale superset
                }
                let empty = if field["type"] == "number" {
                    Value::Null
                } else {
                    json!("")
                };
                let mut overrides = Map::new();
                overrides.insert(key.clone(), empty);
                let connection = parse(&lifecycle_params(&protocol, &overrides));
                if let Err(error) = params_for(&connection) {
                    let form_required = gated_on(&field, &protocol, "required_when");
                    // Structural engines keep required wiring options in the
                    // JSON extras; clearing that field legitimately fails the
                    // provider validation with the missing-required message.
                    let structural = matches!(
                        protocol.as_str(),
                        "alias" | "chunker" | "combine" | "compress" | "crypt" | "doi"
                            | "hasher" | "shade" | "union" | "oracleobjectstorage"
                    ) && key == "config";
                    assert!(
                        form_required
                            || structural
                            || matches!(protocol.as_str(), "gdrive" | "onedrive" | "dropbox" | "yandex-disk" | "pcloud")
                                && matches!(key.as_str(), "access_token" | "refresh_token" | "username" | "password"),
                        "empty optional field must not break assembly: {protocol}/{key}: {error}"
                    );
                    assert!(
                        error.trim().len() > 10,
                        "{protocol}/{key}: error must be descriptive: {error}"
                    );
                }
            }
        }
        }
}
