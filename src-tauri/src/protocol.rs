use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageType {
    // Agent -> Relay
    Register,
    RemoteResponse,
    Pong,

    // Client -> Relay
    RequestRemote,
    Ping,

    // Relay -> Agent
    RemoteRequest,

    // Relay -> Client
    RemoteResult,
    StoreList,

    // Relay <-> Agent & Client
    TunnelData,
    TunnelClose,

    // Relay error response
    Error,

    #[serde(other)]
    Unknown,
}

impl Default for MessageType {
    fn default() -> Self {
        MessageType::Ping
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreInfo {
    pub store_id: String,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Message {
    #[serde(rename = "type")]
    pub msg_type: MessageType,

    // Register (agent)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,

    // Request remote (client)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,

    // Session
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requester: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rdp_port: Option<i32>,

    // Store list
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stores: Option<Vec<StoreInfo>>,

    // Tunnel data (raw TCP bytes - Go encodes/decodes as base64 string in JSON)
    #[serde(default, skip_serializing_if = "Option::is_none", with = "base64_opt")]
    pub data: Option<Vec<u8>>,
}

mod base64_opt {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(data: &Option<Vec<u8>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match data {
            Some(bytes) => serializer.serialize_str(&STANDARD.encode(bytes)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Vec<u8>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt: Option<String> = Option::deserialize(deserializer)?;
        match opt {
            Some(s) => STANDARD
                .decode(s.as_bytes())
                .map(Some)
                .map_err(serde::de::Error::custom),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_serialize_register() {
        let msg = Message {
            msg_type: MessageType::Register,
            store_id: Some("store-bdg-01".to_string()),
            token: Some("secret123".to_string()),
            ..Default::default()
        };

        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains(r#""type":"register""#));
        assert!(json.contains(r#""store_id":"store-bdg-01""#));
        assert!(json.contains(r#""token":"secret123""#));
        assert!(!json.contains("session_id"));
        assert!(!json.contains("data"));
    }

    #[test]
    fn test_tunnel_data_base64() {
        let raw_bytes = vec![0x03, 0x00, 0x00, 0x13]; // Contoh RDP Connection Request header
        let msg = Message {
            msg_type: MessageType::TunnelData,
            session_id: Some("sess-1".to_string()),
            data: Some(raw_bytes.clone()),
            ..Default::default()
        };

        let json = serde_json::to_string(&msg).unwrap();
        // Go standard base64 for [3, 0, 0, 19] is "AwAAEw=="
        assert!(json.contains(r#""data":"AwAAEw==""#));

        // Test deserialize balik dari format Go
        let parsed: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.data, Some(raw_bytes));
    }

    #[test]
    fn test_deserialize_remote_request() {
        let incoming_json = r#"{
            "type": "remote_request",
            "session_id": "sess-xyz-123",
            "requester": "IT Support - Budi"
        }"#;

        let parsed: Message = serde_json::from_str(incoming_json).unwrap();
        assert_eq!(parsed.msg_type, MessageType::RemoteRequest);
        assert_eq!(parsed.session_id, Some("sess-xyz-123".to_string()));
        assert_eq!(parsed.requester, Some("IT Support - Budi".to_string()));
    }
}
