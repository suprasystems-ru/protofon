import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import score_rttm as sc


class ScoreRttmTest(unittest.TestCase):
    def test_perfect_match_der_zero(self):
        rttm = "SPEAKER f 1 0.0 2.0 <NA> <NA> spk0 <NA> <NA>\nSPEAKER f 1 2.0 2.0 <NA> <NA> spk1 <NA> <NA>"
        ref = sc.parse_rttm(rttm)
        hyp = [(0.0, 2.0, "A"), (2.0, 4.0, "B")]
        res = sc.score(ref, hyp)
        self.assertAlmostEqual(res["der"], 0.0, places=6)
        self.assertAlmostEqual(res["segment_accuracy"], 1.0, places=6)
        self.assertEqual(res["speaker_count_ref"], 2)
        self.assertEqual(res["speaker_count_hyp"], 2)

    def test_merged_speakers_causes_confusion(self):
        rttm = "SPEAKER f 1 0.0 2.0 <NA> <NA> spk0 <NA> <NA>\nSPEAKER f 1 2.0 2.0 <NA> <NA> spk1 <NA> <NA>"
        ref = sc.parse_rttm(rttm)
        hyp = [(0.0, 4.0, "A")]
        res = sc.score(ref, hyp)
        self.assertGreater(res["der"], 0.4)
        self.assertEqual(res["speaker_count_hyp"], 1)

    def test_missed_speech_counts_as_miss(self):
        rttm = "SPEAKER f 1 0.0 4.0 <NA> <NA> spk0 <NA> <NA>"
        ref = sc.parse_rttm(rttm)
        hyp = [(0.0, 2.0, "A")]
        res = sc.score(ref, hyp)
        self.assertAlmostEqual(res["miss_rate"], 0.5, places=2)
        self.assertAlmostEqual(res["der"], 0.5, places=2)

    def test_json_segments_ms_parse(self):
        hyp = sc.parse_hyp({"segments": [{"start_ms": 0, "end_ms": 1000, "speaker_name": "Иван"}]})
        self.assertEqual(hyp, [(0.0, 1.0, "Иван")])


if __name__ == "__main__":
    unittest.main()
