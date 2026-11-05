# Deploy pipeline

One flowchart for the diagram benchmark: drawn by beautiful-mermaid (ELK layout in QuickJS), the renderer flowcharts and sequence diagrams take. Arrows are spaced (`A --> B`) so it is not handed to mermaid-rs-renderer.

```mermaid
flowchart TD
    push[git push] --> ci{CI passes?}
    ci -->|no| fix[fix and push again]
    fix --> push
    ci -->|yes| build[build release artifacts]
    subgraph release [Release]
        build --> sign[sign binaries]
        sign --> upload[upload to GitHub]
        upload --> notes[write release notes]
    end
    notes --> tag{tagged?}
    tag -->|no| wait[wait for the next tag]
    tag -->|yes| publish[publish installers]
    publish --> smoke[smoke test the installers]
    smoke -->|fails| rollback[roll back the release]
    rollback --> fix
    smoke -->|passes| done[announce]
```
