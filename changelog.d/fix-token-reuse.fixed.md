- **`lox tui`**, **`lox stream`** and other live connections give the Miniserver time to check the stored token. Before,
  they hung up after 5 seconds and asked for another token each time. With thousands of them, the check takes longer
- **`lox mcp serve`** and other long-running commands keep their token when the config directory is read-only
- Logins over the WebSocket use a JSON Web Token and are encrypted
- **`lox mcp serve`** reads live values over one connection. Before, each read logged in again, and many at once could
  restart the Miniserver
