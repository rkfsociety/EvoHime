//! Core-owned in-memory projection of configured remote MCP servers.
//!
//! The durable source remains Core SQLite. This registry contains only the
//! bounded endpoint and tool catalog needed for agent dispatch.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

/// Maximum discovered tools retained for one configured server.
pub const MAX_TOOLS_PER_SERVER: usize = 32;

/// One discovered MCP tool exposed by a configured server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolDefinition {
    /// Case-sensitive tool name on the MCP server.
    pub tool_name: String,
    /// Optional human-readable title.
    pub title: String,
    /// Untrusted description supplied by the server.
    pub description: String,
    /// Bounded input JSON Schema object supplied by the server.
    pub input_schema: Value,
    /// Whether the user enabled the tool for the agent.
    pub enabled: bool,
}

/// One user-configured remote MCP server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServerDefinition {
    /// Stable Core-owned server identifier.
    pub server_id: String,
    /// User-facing server name.
    pub display_name: String,
    /// Remote Streamable HTTP endpoint.
    pub endpoint: String,
    /// Whether calls to this server are enabled.
    pub enabled: bool,
    /// Bounded tool catalog discovered from this server.
    pub tools: Vec<McpToolDefinition>,
}

/// Shared process-local registry backed by the durable Core-owned catalog.
#[derive(Debug, Clone, Default)]
pub struct McpServerRegistry {
    servers: Arc<RwLock<BTreeMap<String, McpServerDefinition>>>,
}

impl McpServerRegistry {
    /// Replaces one server projection after its durable record is committed.
    pub fn replace(&self, server: McpServerDefinition) -> Result<(), &'static str> {
        let mut servers = self.servers.write().map_err(|_| "registry_unavailable")?;
        servers.insert(server.server_id.clone(), server);
        Ok(())
    }

    /// Removes one server projection after its durable record is deleted.
    pub fn remove(&self, server_id: &str) -> Result<(), &'static str> {
        self.servers
            .write()
            .map_err(|_| "registry_unavailable")?
            .remove(server_id);
        Ok(())
    }

    /// Returns a stable snapshot of configured servers.
    pub fn list(&self) -> Vec<McpServerDefinition> {
        self.servers
            .read()
            .map(|servers| servers.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Resolves an enabled server and tool to its Core-owned endpoint.
    pub fn resolve_call(&self, server_id: &str, tool_name: &str) -> Result<String, &'static str> {
        let servers = self.servers.read().map_err(|_| "registry_unavailable")?;
        let server = servers.get(server_id).ok_or("unknown_server")?;
        if !server.enabled {
            return Err("server_disabled");
        }
        if !server
            .tools
            .iter()
            .any(|tool| tool.tool_name == tool_name && tool.enabled)
        {
            return Err("tool_not_allowed");
        }
        Ok(server.endpoint.clone())
    }
}
