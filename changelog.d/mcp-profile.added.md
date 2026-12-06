- **`lox mcp serve --profile <name>`** removes tools and controls from the MCP server, for assistants that must never
  open a door. Denied controls disappear from every listing and every tool refuses them, `send_command` and scenes
  included.
  - The built-in `no-access-control` removes door locks, gates, the alarm, intercoms, NFC Code Touches, door openers
    wired as push-buttons, and the user and access tools
  - Define your own under `mcp_profiles:` in the config: deny tool categories or tools, and controls by type, room or
    name. Pick one with `--profile`, `LOX_MCP_PROFILE` or `mcp_profile:`
  - `lox mcp tools --profile <name>` lists what a client will see
