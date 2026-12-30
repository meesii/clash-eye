use std::collections::HashMap;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoVersionResponse {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub meta: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoConnectionsSnapshot {
    #[serde(default)]
    pub connections: Option<Vec<MihomoConnection>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoConnection {
    pub id: String,
    pub metadata: MihomoConnMetadata,
    #[serde(default)]
    pub upload: u64,
    #[serde(default)]
    pub download: u64,
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(rename = "providerChains", default)]
    pub provider_chains: Vec<String>,
    #[serde(default)]
    pub rule: String,
    #[serde(rename = "rulePayload", default)]
    pub rule_payload: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoConnMetadata {
    #[serde(default)]
    pub network: String,
    #[serde(rename = "type", default)]
    pub conn_type: String,
    #[serde(rename = "sourceIP", default)]
    pub source_ip: String,
    #[serde(rename = "destinationIP", default)]
    pub destination_ip: String,
    #[serde(rename = "sourcePort", default)]
    pub source_port: String,
    #[serde(rename = "destinationPort", default)]
    pub destination_port: String,
    #[serde(default)]
    pub host: String,
    #[serde(rename = "sniffHost", default)]
    pub sniff_host: String,
    #[serde(rename = "remoteDestination", default)]
    pub remote_destination: String,
    #[serde(default)]
    pub process: String,
    #[serde(rename = "processPath", default)]
    pub process_path: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoLogMessage {
    #[serde(default)]
    pub payload: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoProxiesResponse {
    #[serde(default)]
    pub proxies: HashMap<String, MihomoProxyEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoProxyEntry {
    #[serde(rename = "dialer-proxy", default)]
    pub dialer_proxy: String,
    #[serde(default)]
    pub now: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoProvidersResponse {
    #[serde(default)]
    pub providers: HashMap<String, MihomoProxyProvider>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoProxyProvider {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "vehicleType", default)]
    pub vehicle_type: String,
    #[serde(default)]
    pub proxies: Vec<MihomoProviderProxyItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoProviderProxyItem {
    #[serde(default)]
    pub name: String,
}
