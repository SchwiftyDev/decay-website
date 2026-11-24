# Body preview bundles

These are the static DBAV previews the `/character` island loads. They are
generated, not hand-authored; the exporter is
`decay/tools/avatar/export_preview.py` and the source is
`assets/Untitled.blend` (`BodyA` and `BodyB`).

The exporter removes the armature and animations, applies the object transform,
decimates to 45%, and writes a single indexed mesh with the body material.

| file | source | vertices | polygons | bytes | sha256 |
|---|---|---|---|---|---|
| `body_a.glb` | `BodyA` | 3237 | 6450 | 153696 | `ac6714eb6585ae81c08a51f5f06e1ff0386e077e2d3ec775dc3493cc5228c268` |
| `body_b.glb` | `BodyB` | 3237 | 6450 | 153788 | `0f19d8eca3084d416e2919488a271c565425f3c7108a403aea50482db602d56b` |

Regenerate both in Blender:

```python
exec(open(r"E:/Projects/idk/decay/tools/avatar/export_preview.py").read())
```

The manifest is written to `website/tmp/avatar-preview.json`, outside the served
tree. The form still saves the body, fit and tint when WebGL is unavailable;
the preview is an enhancement, not the record.
