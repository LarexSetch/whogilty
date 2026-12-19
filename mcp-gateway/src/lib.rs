//! Whogilty MCP server: forwards tool calls to the backend and answers questions about the structure of project
//! files itself. The application serves it at `/mcp` (`http`); the binary of this crate serves it over stdio.

pub mod backend;
pub mod config;
pub mod git;
pub mod http;
pub mod rpc;
pub mod structure;
mod tools;
