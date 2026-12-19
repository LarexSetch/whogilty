//! Whogilty MCP server: forwards tool calls to the backend. The application serves it at `/mcp`. It never opens a file of
//! the project.

pub mod backend;
pub mod http;
pub mod rpc;
mod tools;
