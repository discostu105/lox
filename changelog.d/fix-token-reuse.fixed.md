- **`lox mcp serve`** and other long-running commands keep their token when the config directory is read-only. Before,
  they requested a new one for every live connection, and the Miniserver keeps each for weeks
