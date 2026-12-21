"""Controles negativos do analisador; nenhuma fixture externa ou rede."""
import unittest

from streaming_controls import example, validate


class Controls(unittest.TestCase):
    def test_different_absolute_epoch_per_arm_is_not_a_delay(self):
        for through, missing in [("sse", ["apply", "paint"]), ("apply", ["paint"]), ("paint", [])]:
            with self.subTest(through=through):
                out = validate(example(through))
                self.assertTrue(out["controles_aprovados"])
                self.assertEqual(out["camadas_nao_medidas"], missing)
                self.assertEqual(out["diagnostico"][through][through]["mediana_us"], 40_000)

    def test_mislabeled_ui_observer_cannot_claim_paint(self):
        doc = example()
        for pair in doc["delay_by_stage"]["paint"]:
            for key in ("first", "second"):
                pair[key]["marks"]["pixel_text"] = pair[key]["marks"]["app_text"]
        self.assertFalse(validate(doc)["controles_aprovados"])

    def test_known_delay_at_wrong_boundary_is_detected(self):
        doc = example()
        for pair in doc["delay_by_stage"]["paint"]:
            for key in ("first", "second"):
                if pair[key]["arm"] == "B":
                    pair[key]["marks"]["app_text"] += 40_000
        out = validate(doc)
        self.assertFalse(out["controles_aprovados"])
        self.assertFalse(out["diagnostico"]["paint"]["apply"]["ok"])
        self.assertFalse(out["diagnostico"]["paint"]["paint"]["ok"])

    def test_biased_aa_and_variance_do_not_become_improvements(self):
        for signs in [(1, 1, 1, 1), (1, -1, 1, -1)]:
            doc = example()
            for i, pair in enumerate(doc["aa"]):
                for key in ("first", "second"):
                    if pair[key]["arm"] == "B":
                        pair[key]["marks"]["pixel_text"] += signs[i] * 6_000
            self.assertFalse(validate(doc)["controles_aprovados"])

    def test_missing_observation_is_invalid_not_zero(self):
        doc = example()
        doc["aa"][0]["first"]["marks"]["pixel_text"] = None
        with self.assertRaisesRegex(ValueError, "indisponível"):
            validate(doc)

    def test_invalid_temporal_order_and_missing_pairs_fail_closed(self):
        doc = example()
        doc["aa"][0]["first"]["marks"]["pixel_text"] = 0
        with self.assertRaisesRegex(ValueError, "fora de ordem"):
            validate(doc)
        doc = example()
        doc["aa"].pop()
        with self.assertRaisesRegex(ValueError, "incompletos"):
            validate(doc)

    def test_each_cited_boundary_needs_its_own_positive_control(self):
        doc = example()
        del doc["delay_by_stage"]["apply"]
        with self.assertRaisesRegex(ValueError, "cada camada"):
            validate(doc)

    def test_order_must_alternate(self):
        doc = example()
        p = doc["aa"][1]
        p["first"], p["second"] = p["second"], p["first"]
        with self.assertRaisesRegex(ValueError, "Alterne"):
            validate(doc)


if __name__ == "__main__":
    unittest.main()

