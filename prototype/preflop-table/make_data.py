"""`gto-solver --preflop ... `의 결과 JSON을 화면 시제품이 읽는 data.js로 줄인다.

사용법: python3 make_data.py <결과.json> [<결과.json> ...] > data.js
"""

import json
import sys


def rounded(value, digits):
    return None if value is None else round(value, digits)


def significant(value):
    """거의 오지 않는 상황에서도 패끼리 비교할 수 있게 유효 숫자 네 자리를 남긴다."""
    return float(f"{value:.4g}")


def shrink(result):
    flop_values = result["flop_values"]
    check = flop_values.get("check")
    return {
        "stack": result["starting_stack"],
        "converged": flop_values.get("converged", False),
        "note": flop_values["note"],
        "checkLoss": rounded(check and check["loss_bb"], 4),
        "sbEv": rounded(result["sb_average_ev"], 4),
        "flops": {f["path"]: f["pot"] for f in result["flops"]},
        "decisions": {
            d["path"]: {
                "player": d["player"],
                "reach": rounded(d["reach"], 6),
                "actions": d["actions"],
                "average": [rounded(f, 4) for f in d["average_frequencies"]],
                "hands": {
                    h["hand_class"]: [
                        significant(h["reach"]),
                        [rounded(f, 4) for f in h["frequencies"]],
                        [rounded(e, 4) for e in h["action_evs"]],
                    ]
                    for h in d["hand_classes"]
                },
            }
            for d in result["decisions"]
        },
    }


tables = []
for path in sys.argv[1:]:
    with open(path, encoding="utf-8") as file:
        tables.append(shrink(json.load(file)))
tables.sort(key=lambda table: table["stack"])
print("window.PREFLOP_TABLES = " + json.dumps(tables, ensure_ascii=False, separators=(",", ":")) + ";")
