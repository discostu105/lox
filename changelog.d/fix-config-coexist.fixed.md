- **`lox web`** goes on after somebody saves the program with a new version of Loxone Config. It shows the new version
  and asks whether to accept it. Before, no change could be saved anymore
- **`lox config push`** and **`lox web`** draw a wire to an actuator through its reference on the page when that has no
  wires yet. Before, the next save in Loxone Config could disconnect the actuator
