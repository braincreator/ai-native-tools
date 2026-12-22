#!/usr/bin/env python
"""Генератор детерминированной фикстуры Decider (router_tiny.onnx).

Чистый stdlib (torch/onnx не нужны): ONNX-protobuf собирается байт в байт
hand-written энкодером ниже — любой запуск даёт бит-в-бит тот же файл.

Модель: один узел Gemm (linear 4→6, transB) — вход `feats` [N, 4],
выход `logits` [N, 6]. Классы = континуум Budget (src/inference.rs):
    0 cache, 1 fast, 2 normal, 3 multi, 4 tools_sim, 5 deep

ФОРМУЛА ВЕСОВ (единственный источник истины — эта шапка):
    W[o][i] =  8.0, если (o, i) == (2, 0)   # feats[0]=1 → класс 2 (normal)
    W[o][i] =  8.0, если (o, i) == (5, 1)   # feats[1]=1 → класс 5 (deep)
    W[o][i] = -2.0, если i < 2 (все прочие пары)
    W[o][i] =  0.0, если i >= 2
    b[o]    =  0.0
Softmax на одном «горячём» классе: e^8 / (e^8 + 5·e^-2) ≈ 0.9998 > 0.9 —
порог уверенности тестов (fixture_decides_deterministically,
decide_chooses_a_budget) выполнен.

Файл weights-inline (raw_data внутри onnx): отдельный .data не нужен.

ЗАПУСК (интерпретатор — любой python3, без сторонних пакетов):
    python3 tests/fixtures/gen_router_fixture.py
"""
from __future__ import annotations

import os
import struct

HERE = os.path.dirname(os.path.abspath(__file__))

N_CLASSES, N_FEATS = 6, 4


def w(o: int, i: int) -> float:
    if (o, i) == (2, 0) or (o, i) == (5, 1):
        return 8.0
    if i < 2:
        return -2.0
    return 0.0


# ── минимальный protobuf-энкодер (wire types 0/2/5 достаточно) ──────────────
def varint(value: int) -> bytes:
    out = bytearray()
    while True:
        bits = value & 0x7F
        value >>= 7
        if value:
            out.append(bits | 0x80)
        else:
            out.append(bits)
            return bytes(out)


def tag(field: int, wire: int) -> bytes:
    return varint((field << 3) | wire)


def vint(field: int, value: int) -> bytes:
    return tag(field, 0) + varint(value)


def blob(field: int, payload: bytes) -> bytes:
    return tag(field, 2) + varint(len(payload)) + payload


def fixed32(field: int, value: float) -> bytes:
    return tag(field, 5) + struct.pack("<f", value)


def s(field: int, text: str) -> bytes:
    return blob(field, text.encode())


# ── ONNX-сообщения (номера полей из onnx/onnx onnx.proto3) ──────────────────
def attr_float(name: str, value: float) -> bytes:
    # AttributeProto: name=1 (str), f=2 (float, fixed32), type=20 (FLOAT=1)
    return s(1, name) + fixed32(2, value) + vint(20, 1)


def attr_int(name: str, value: int) -> bytes:
    # AttributeProto: name=1, i=3 (int64), type=20 (INT=2)
    return s(1, name) + vint(3, value) + vint(20, 2)


def tensor_f32(name: str, dims: list[int], data: list[float]) -> bytes:
    # TensorProto: dims=1 (packed varint), data_type=2 (FLOAT=1),
    # name=8, raw_data=9
    dims_packed = b"".join(varint(d) for d in dims)
    return (
        blob(1, dims_packed)
        + vint(2, 1)
        + s(8, name)
        + blob(9, struct.pack(f"<{len(data)}f", *data))
    )


def value_info(name: str, shape: list[bytes]) -> bytes:
    # ValueInfoProto: name=1 (string), type=2 (message TypeProto)
    # TypeProto.tensor_type=1 (message) → elem_type=1 (FLOAT=1), shape=2
    # (message TensorShapeProto) → dim=1 (repeated message Dimension:
    # dim_value=1 / dim_param=2)
    dims = b"".join(blob(1, d) for d in shape)
    tensor = vint(1, 1) + blob(2, dims)      # Tensor: elem_type=1, shape=2
    type_proto = blob(1, tensor)             # TypeProto: tensor_type=1
    return s(1, name) + blob(2, type_proto)


def dim_param(name: str) -> bytes:
    return s(2, name)


def dim_value(value: int) -> bytes:
    return vint(1, value)


def build() -> bytes:
    weight = [w(o, i) for o in range(N_CLASSES) for i in range(N_FEATS)]
    bias = [0.0] * N_CLASSES

    # NodeProto: input=1 (repeated string), output=2 (repeated string),
    # name=3, op_type=4, attribute=5 (repeated message)
    gemm = (
        s(1, "feats")
        + s(1, "lin.weight")
        + s(1, "lin.bias")
        + s(2, "logits")
        + s(3, "Gemm_0")
        + s(4, "Gemm")
        + blob(5, attr_float("alpha", 1.0))
        + blob(5, attr_float("beta", 1.0))
        + blob(5, attr_int("transA", 0))
        + blob(5, attr_int("transB", 1))
    )
    graph = (
        blob(1, gemm)                                   # node
        + s(2, "router_tiny")                           # name
        + blob(5, tensor_f32("lin.weight", [N_CLASSES, N_FEATS], weight))  # initializer
        + blob(5, tensor_f32("lin.bias", [N_CLASSES], bias))               # initializer
        + blob(11, value_info("feats", [dim_param("N"), dim_param("feats_dim")]))  # input
        + blob(12, value_info("logits", [dim_param("N"), dim_value(N_CLASSES)]))   # output
    )
    # ModelProto: ir_version=1 (9), producer_name=2, producer_version=3,
    # doc_string=6, graph=7, opset_import=8 (domain="" version=17)
    opset = s(1, "") + vint(2, 17)
    doc = (
        "brain-rt fixture: Gemm 4->6, weights by the formula in "
        "tests/fixtures/gen_router_fixture.py; feats[0]=1 -> class 2 "
        "(normal), feats[1]=1 -> class 5 (deep). Synthetic, no training."
    )
    return (
        vint(1, 9)
        + s(2, "gen_router_fixture.py")
        + s(3, "1")
        + s(6, doc)
        + blob(7, graph)
        + blob(8, opset)
    )


def self_check() -> None:
    # softmax-проверка формулы без onnx: тот же расчёт, что в Decider::decide
    import math

    for feats in ([1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]):
        logits = [
            sum(w(o, i) * feats[i] for i in range(N_FEATS)) for o in range(N_CLASSES)
        ]
        top = max(logits)
        exps = [math.exp(v - top) for v in logits]
        best = exps.index(max(exps))
        conf = exps[best] / sum(exps)
        assert conf > 0.9, (feats, best, conf)
        expected = 2 if feats[0] == 1.0 else 5
        assert best == expected, (feats, best)
        print(f"  feats={feats} -> class {best}, confidence {conf:.6f}")


def main() -> None:
    self_check()
    path = os.path.join(HERE, "router_tiny.onnx")
    with open(path, "wb") as f:
        f.write(build())
    print(f"written {path} ({os.path.getsize(path)} bytes, weights inline)")


if __name__ == "__main__":
    main()
