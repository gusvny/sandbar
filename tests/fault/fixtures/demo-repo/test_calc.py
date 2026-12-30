import unittest

from calc import add, div


class CalcTest(unittest.TestCase):
    def test_add(self):
        self.assertEqual(add(2, 3), 5)

    def test_div_returns_exact_quotient(self):
        self.assertEqual(div(5, 2), 2.5)

    def test_div_negative(self):
        self.assertEqual(div(-7, 2), -3.5)


if __name__ == "__main__":
    unittest.main()
