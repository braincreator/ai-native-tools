#!/usr/bin/env python
"""Генератор СТАТИЧЕСКОЙ фикстуры TextEmbed.

То же, что gen_embed_fixture.py (формула весов единая — синхронно с
src/embed.rs), но оси зафиксированы [2,16] (без dynamic_axes): честная
фикстура статического графа — ort отвергнет любой другой шейп.

ЗАПУСК (нужен torch; интерпретатор — любой python с установленным torch):
    python3 tests/fixtures/gen_embed_fixture_static.py
"""
from __future__ import annotations

import os

import numpy as np
import torch
import torch.nn.functional as F

HERE = os.path.dirname(os.path.abspath(__file__))

VOCAB, D_IN, D_OUT = 32, 16, 32
B, S = 2, 16


def w_emb() -> np.ndarray:
    i = np.arange(VOCAB)[:, None]
    j = np.arange(D_IN)[None, :]
    return (((i * 31 + j * 17) % 13) - 6).astype(np.float32) / 7.0


def w_proj() -> np.ndarray:
    o = np.arange(D_OUT)[:, None]
    i = np.arange(D_IN)[None, :]
    return (((o * 29 + i * 11) % 19) - 9).astype(np.float32) / 11.0


def b_proj() -> np.ndarray:
    o = np.arange(D_OUT)
    return (((o * 7) % 5) - 2).astype(np.float32) / 13.0


class TinyPooled(torch.nn.Module):
    def __init__(self):
        super().__init__()
        self.emb = torch.nn.Embedding(VOCAB, D_IN, padding_idx=0)
        self.proj = torch.nn.Linear(D_IN, D_OUT)
        with torch.no_grad():
            self.emb.weight.copy_(torch.from_numpy(w_emb()))
            self.proj.weight.copy_(torch.from_numpy(w_proj()))
            self.proj.bias.copy_(torch.from_numpy(b_proj()))

    def forward(self, input_ids: torch.Tensor,
                attention_mask: torch.Tensor) -> torch.Tensor:
        h = self.proj(self.emb(input_ids))
        mask = attention_mask.unsqueeze(-1).to(h.dtype)
        emb = (h * mask).sum(dim=1) / mask.sum(dim=1).clamp(min=1e-9)
        return F.normalize(emb, p=2, dim=-1)


def main() -> None:
    model = TinyPooled().eval()
    onnx_path = os.path.join(HERE, "embed_tiny_static_b2s16.onnx")
    ids = torch.ones((B, S), dtype=torch.int64)
    ids[0, S // 2:] = 0
    mask = (ids > 0).to(torch.int64)
    # Фикс. оси: dynamic_axes НЕ передаётся вовсе (см.
    # tools/onnx_export_text.py: передача None ≠ отсутствие).
    with torch.no_grad():
        torch.onnx.export(
            model, (ids, mask), onnx_path,
            input_names=["input_ids", "attention_mask"],
            output_names=["embeddings"],
            opset_version=17, do_constant_folding=True, dynamo=False,
        )
    # самопроверка: torch == формула numpy
    with torch.no_grad():
        got = model(ids, mask).numpy()
    we, wp, bp = w_emb(), w_proj(), b_proj()
    for row in range(B):
        ids_r = ids[row].tolist()
        toks = [t for t, m in zip(ids_r, mask[row].tolist()) if m]
        acc = bp + we[toks] @ wp.T
        mean = acc.mean(axis=0)
        want = mean / np.linalg.norm(mean)
        assert np.allclose(got[row], want, atol=1e-6), row
    print(f"[gen-embed-fixture-static] {onnx_path} "
          f"(оси [{B},{S}], dim {D_OUT}); формула самопроверена")


if __name__ == "__main__":
    main()
