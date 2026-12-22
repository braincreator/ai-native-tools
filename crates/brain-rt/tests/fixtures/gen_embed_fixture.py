#!/usr/bin/env python
"""Генератор детерминированной фикстуры TextEmbed.

Паттерн router_tiny.onnx: крошечная модель с ИЗВЕСТНЫМИ весами и
заранее вычислимыми ответами — cargo-тест local/brain-rt/src/embed.rs
считает ожидаемый вектор ПО ФОРМУЛЕ ВЕСОВ (numpy-зеркало вручную на
Rust) и сверяет < 1e-5. Никакого обучения, никакого рандома: любой
перезапуск даёт бит-в-бит те же артефакты.

ФОРМУЛА ВЕСОВ (единый канон с embed.rs — при правке синхронно!):
    W_emb[i][j]  = ((i*31 + j*17) % 13 - 6) / 7.0    vocab 32, d 16
    W_proj[o][i] = ((o*29 + i*11) % 19 - 9) / 11.0   Linear 16 → 32
    b[o]         = ((o*7) % 5 - 2) / 13.0
Граф: Embedding → Linear → mean-pool по attention_mask → L2 (как у
живого ONNX-экспорта текст-энкодера: opset 17, dynamic axes,
входы input_ids/attention_mask, выход embeddings).

ТОКЕНАЙЗЕР char-level (tokenizer.json, WordLevel):
    <pad>=0 <unk>=1 'a'..'z'=2..27 ' '=28 '.'=29 '-'=30 ','=31
Претокенизатор Split(Regex "(.)", Isolated) — посимвольно; всё вне
словаря → <unk>.

ЗАПУСК (нужен torch; интерпретатор — любой python с установленным torch):
    python3 tests/fixtures/gen_embed_fixture.py
"""
from __future__ import annotations

import json
import os

import numpy as np
import torch
import torch.nn.functional as F

HERE = os.path.dirname(os.path.abspath(__file__))

VOCAB, D_IN, D_OUT = 32, 16, 32
CHARS = ["<pad>", "<unk>"] + [chr(c) for c in range(ord("a"), ord("z") + 1)] \
    + [" ", ".", "-", ","]
assert len(CHARS) == VOCAB, f"vocab сломан: {len(CHARS)}"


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
    """Граф живого экспорта в миниатюре: mean-pool + L2 внутри."""

    def __init__(self):
        super().__init__()
        self.emb = torch.nn.Embedding(VOCAB, D_IN, padding_idx=0)
        self.proj = torch.nn.Linear(D_IN, D_OUT)
        with torch.no_grad():  # детерминированные веса по формуле
            self.emb.weight.copy_(torch.from_numpy(w_emb()))
            self.proj.weight.copy_(torch.from_numpy(w_proj()))
            self.proj.bias.copy_(torch.from_numpy(b_proj()))

    def forward(self, input_ids: torch.Tensor,
                attention_mask: torch.Tensor) -> torch.Tensor:
        h = self.proj(self.emb(input_ids))
        mask = attention_mask.unsqueeze(-1).to(h.dtype)
        emb = (h * mask).sum(dim=1) / mask.sum(dim=1).clamp(min=1e-9)
        return F.normalize(emb, p=2, dim=-1)


def build_tokenizer_json() -> dict:
    vocab = {tok: i for i, tok in enumerate(CHARS)}
    return {
        "version": "1.0",
        "truncation": None,
        "padding": None,
        "added_tokens": [
            {"id": 0, "content": "<pad>", "single_word": False,
             "lstrip": False, "rstrip": False, "normalized": False,
             "special": True},
            {"id": 1, "content": "<unk>", "single_word": False,
             "lstrip": False, "rstrip": False, "normalized": False,
             "special": True},
        ],
        "normalizer": None,
        # посимвольная разбивка: каждый матч "." — отдельный претокен
        "pre_tokenizer": {"type": "Split",
                          "pattern": {"Regex": "(.)"},
                          "behavior": "Isolated", "invert": False},
        "post_processor": None,
        "decoder": None,
        "model": {"type": "WordLevel", "vocab": vocab,
                  "unk_token": "<unk>"},
    }


def main() -> None:
    torch.manual_seed(0)  # формально: весов от рандома здесь нет
    model = TinyPooled().eval()
    onnx_path = os.path.join(HERE, "embed_tiny.onnx")
    ids = torch.tensor([[2, 3, 4, 0, 0], [5, 6, 7, 8, 0]],
                       dtype=torch.int64)
    mask = (ids > 0).to(torch.int64)
    with torch.no_grad():
        torch.onnx.export(
            model, (ids, mask), onnx_path,
            input_names=["input_ids", "attention_mask"],
            output_names=["embeddings"],
            dynamic_axes={"input_ids": {0: "batch", 1: "seq"},
                          "attention_mask": {0: "batch", 1: "seq"},
                          "embeddings": {0: "batch"}},
            opset_version=17, do_constant_folding=True, dynamo=False,
        )
    with open(os.path.join(HERE, "embed_tiny_tokenizer.json"), "w",
              encoding="utf-8") as f:
        json.dump(build_tokenizer_json(), f, indent=1, ensure_ascii=False)

    # самопроверка: torch-выход == формула, посчитанная numpy напрямую
    with torch.no_grad():
        got = model(ids, mask).numpy()
    we, wp, bp = w_emb(), w_proj(), b_proj()
    for row, mid in ((0, [2, 3, 4]), (1, [5, 6, 7, 8])):
        acc = bp + we[mid] @ wp.T
        mean = acc.mean(axis=0)
        want = mean / np.linalg.norm(mean)
        assert np.allclose(got[row], want, atol=1e-6), row
    print(f"[gen-embed-fixture] {onnx_path} + embed_tiny_tokenizer.json "
          f"(vocab {VOCAB}, dim {D_OUT}); формула самопроверена")


if __name__ == "__main__":
    main()
