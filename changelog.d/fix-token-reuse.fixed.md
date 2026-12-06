- **`lox mcp serve`** and other long-running commands keep their token when the config directory is read-only. Before,
  they requested a new one for every live connection, and the Miniserver keeps each for weeks
- **`lox tui`**, **`lox stream`** and other live connections ask for a JSON Web Token, encrypted. Before, they asked for
  a kind of token that newer firmware may not accept again
