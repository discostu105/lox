- **`lox config push`**: waits longer for a restarted Miniserver to tell when its rules changed. Before, the next
  push could refuse for no reason
- **`lox config push`**: goes ahead after a mere restart of the Miniserver. Before, it took the restart for a rule
  change made in the app
