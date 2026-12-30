# Flow Diagrams

```mermaid
flowchart LR
      E((Token X))-->A;
      F((Token Y))-->A;
      A{LBRouter}-->|creates pairs| B(LBFactory);
      A-->|swaps, deposits, withdraws| C;
      B-->|creates and manages| C(LBPair);
      C-->|tells about every action| D(Hooks, optional);
      G{LBQuoter}-->|asks for prices| C;
      style A stroke:#649,stroke-width:2px;
      style B stroke:#649,stroke-width:2px;
      style C stroke:#67d,stroke-width:2px;
      style D stroke:#67d,stroke-width:1px;
      style E stroke:#ce8,stroke-width:1px;
      style F stroke:#ce8,stroke-width:1px;
      style G stroke:#649,stroke-width:2px;
```
