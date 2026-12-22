#!/usr/bin/env python3
"""Verifica controles de uma sonda de streaming; não coleta nem mede o aplicativo."""
import argparse
import json
import statistics
import sys

MAX_BYTES = 512 * 1024
MARKS = ("send", "sse_text", "app_text", "pixel_text")
STAGES = dict(zip(("sse", "apply", "paint"), zip(MARKS, MARKS[1:])))


def check(condition, message):
    if not condition:
        raise ValueError(message)


def exact(obj, keys, field):
    check(isinstance(obj, dict) and set(obj) == set(keys), f"Campos inválidos: {field}")


def integer(value, lo, hi):
    return type(value) is int and lo <= value <= hi


def validate_run(run, stage_index):
    exact(run, MARKS, "marcas")
    for i, mark in enumerate(MARKS):
        v = run[mark]
        if i <= stage_index + 1:
            check(integer(v, 0, 2**63 - 1), f"Marca obrigatória indisponível: {mark}")
        else:
            check(v is None, f"Marca além do escopo pré-declarado: {mark}")
    times = [run[mark] for mark in MARKS[:stage_index + 2]]
    check(times == sorted(times), "Marcas fora de ordem; confira o evento e o relógio")
    return {s: run[hi] - run[lo] for s, (lo, hi) in STAGES.items() if run[hi] is not None}


def validate(doc):
    exact(doc, ("schema", "plan", "aa", "delay_by_stage"), "documento")
    check(type(doc["schema"]) is int and doc["schema"] == 1, "Versão não reconhecida")
    p = doc["plan"]
    exact(p, ("through", "delay_us", "tolerance_us", "pairs_per_control"), "plano")
    check(isinstance(p["through"], str) and p["through"] in STAGES, "Camada inválida")
    names = list(STAGES)
    last = names.index(p["through"])
    observed = names[:last + 1]
    exact(doc["delay_by_stage"], observed, "um controle com atraso para cada camada")
    n, tol, dt = (p[k] for k in ("pairs_per_control", "tolerance_us", "delay_us"))
    check(integer(n, 4, 40) and n % 2 == 0, "Use 4 a 40 pares, em quantidade par")
    check(integer(tol, 1, 1_000_000) and integer(dt, 2 * tol + 1, 5_000_000),
          "O atraso planejado precisa ser maior que duas vezes a tolerância")
    stage_rows = {}
    series = {"aa": doc["aa"], **doc["delay_by_stage"]}
    for mode, pairs in series.items():
        check(isinstance(pairs, list) and len(pairs) == n, f"Pares incompletos: {mode}")
        by_stage = {s: [] for s in observed}
        first_order = None
        for i, pair in enumerate(pairs):
            exact(pair, ("first", "second"), "par")
            arms = {}
            for slot in ("first", "second"):
                seen = pair[slot]
                exact(seen, ("arm", "marks"), "execução")
                arm = seen["arm"]
                check(isinstance(arm, str) and arm in ("A", "B") and arm not in arms,
                      "Cada par exige um controle A e um braço B")
                arms[arm] = validate_run(seen["marks"], last)
            order = pair["first"]["arm"]
            if first_order is None:
                first_order = order
            check((order == first_order) == (i % 2 == 0), "Alterne AB e BA dentro de cada controle")
            for s in by_stage:
                by_stage[s].append(arms["B"][s] - arms["A"][s])
        stage_rows[mode] = by_stage

    results = {}
    enough = (3 * n + 3) // 4  # no mínimo 75% dos pares dentro da tolerância
    for mode, by_stage in stage_rows.items():
        results[mode] = {}
        for s, effects in by_stage.items():
            expected = dt if mode == s else 0
            hits = sum(abs(x - expected) <= tol for x in effects)
            results[mode][s] = {
                "delta_b_menos_a_us": effects,
                "mediana_us": statistics.median(effects),
                "esperado_us": expected,
                "pares_na_tolerancia": hits,
                "maior_erro_absoluto_us": max(abs(x - expected) for x in effects),
                "ok": hits >= enough and abs(statistics.median(effects) - expected) <= tol,
            }
    return {"controles_aprovados": all(r["ok"] for by_stage in results.values() for r in by_stage.values()),
            "camadas_nao_medidas": names[last + 1:], "pares_por_controle": n, "diagnostico": results}


def example(through="paint"):
    """Números artificiais sem relógio real: exercício do analisador."""
    plan = dict(through=through, delay_us=40_000, tolerance_us=3_000, pairs_per_control=4)
    names = list(STAGES)
    end = names.index(through) + 1
    doc = dict(schema=1, plan=plan, aa=[], delay_by_stage={s: [] for s in names[:end]})
    for mode, rows in {"aa": doc["aa"], **doc["delay_by_stage"]}.items():
        for i in range(4):
            base = 1_000_000 + i * 2_000_000
            def item(arm):
                start = base + (1_000_000 if (arm == "B") == (i % 2 == 0) else 0)
                marks = dict.fromkeys(MARKS)
                for idx, mark in enumerate(MARKS[:end + 1]):
                    spent = idx * 10_000
                    if mode != "aa" and arm == "B" and idx > names.index(mode):
                        spent += plan["delay_us"]
                    marks[mark] = start + spent
                return dict(arm=arm, marks=marks)
            a, b = item("A"), item("B")
            first, second = (b, a) if i % 2 else (a, b)
            rows.append(dict(first=first, second=second))
    return doc


def no_duplicate_keys(pairs):
    d = {}
    for k, v in pairs:
        check(k not in d, "JSON com campo duplicado")
        d[k] = v
    return d


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--exemplo", choices=tuple(STAGES), help="imprime exemplo artificial para a camada escolhida")
    modes.add_argument("--validar", metavar="JSON", help="valida os controles e imprime o diagnóstico")
    args = parser.parse_args()
    if args.exemplo:
        print(json.dumps(example(args.exemplo), indent=2))
        return 0
    try:
        with open(args.validar, "rb") as f:
            raw = f.read(MAX_BYTES + 1)
        check(len(raw) <= MAX_BYTES, "Arquivo acima de 512 KiB")
        out = validate(json.loads(raw, object_pairs_hook=no_duplicate_keys))
    except (OSError, TypeError, ValueError, RecursionError) as exc:
        print(f"Não foi possível validar: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(out, indent=2, ensure_ascii=True))
    return 0 if out["controles_aprovados"] else 1


if __name__ == "__main__":
    sys.exit(main())

