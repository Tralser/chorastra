from pathlib import Path
import sys, tempfile, unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import hashlib
import os

from synodia.adjuntos import MAX_ADJUNTO_BYTES, MAX_POR_CONSULTA, guardar, ruta, rutas
from synodia.policy import PolicyError


class TestAdjuntos(unittest.TestCase):
    def test_guardar_y_ruta_relee_contenido(self):
        raw = "hola\nmundo UTF-8: áéíóú\n".encode("utf-8")
        esperado_sha = hashlib.sha256(raw).hexdigest()[:16]
        with tempfile.TemporaryDirectory() as home:
            meta = guardar(home, "notas.txt", raw)
            self.assertEqual(
                meta,
                {"sha256_16": esperado_sha, "nombre": "notas.txt", "bytes": len(raw)},
            )
            archivo = ruta(home, esperado_sha)
            self.assertEqual(archivo, Path(home) / "adjuntos" / esperado_sha / "notas.txt")
            self.assertEqual(archivo.read_bytes(), raw)

    def test_guardar_idempotente_no_reescribe_y_mantiene_un_solo_archivo(self):
        raw = b"contenido repetido\n"
        with tempfile.TemporaryDirectory() as home:
            meta1 = guardar(home, "log.txt", raw)
            archivo = ruta(home, meta1["sha256_16"])
            os.utime(archivo, (1_000_000, 1_000_000))

            meta2 = guardar(home, "log.txt", raw)
            self.assertEqual(meta1, meta2)
            self.assertEqual(int(archivo.stat().st_mtime), 1_000_000)
            self.assertEqual(len(list(archivo.parent.iterdir())), 1)

    def test_rechaza_nombre_tipo_vacio_o_largo(self):
        with tempfile.TemporaryDirectory() as home:
            for nombre in (None, 123, "", "a" * 117 + ".txt"):
                with self.subTest(nombre=nombre):
                    with self.assertRaises(PolicyError):
                        guardar(home, nombre, b"ok")

    def test_rechaza_nombre_caracteres_prohibidos_o_puntos(self):
        with tempfile.TemporaryDirectory() as home:
            for nombre in ("sub/a.txt", "sub\\a.txt", "C:a.txt", "a\nb.txt", "a\x07b.txt", ".", ".."):
                with self.subTest(nombre=nombre):
                    with self.assertRaises(PolicyError):
                        guardar(home, nombre, b"ok")

    def test_rechaza_extension_no_permitida(self):
        with tempfile.TemporaryDirectory() as home:
            for nombre in ("imagen.png", "programa.exe", "sin_extension"):
                with self.subTest(nombre=nombre):
                    with self.assertRaises(PolicyError):
                        guardar(home, nombre, b"ok")

    def test_rechaza_nombre_credencial(self):
        with tempfile.TemporaryDirectory() as home:
            for nombre in (".env", "token.txt"):
                with self.subTest(nombre=nombre):
                    with self.assertRaises(PolicyError):
                        guardar(home, nombre, b"clave=123")

    def test_rechaza_raw_vacio_o_mayor_que_maximo(self):
        with tempfile.TemporaryDirectory() as home:
            with self.assertRaises(PolicyError):
                guardar(home, "vacio.txt", b"")
            with self.assertRaises(PolicyError):
                guardar(home, "grande.txt", b"x" * (MAX_ADJUNTO_BYTES + 1))

    def test_rechaza_raw_con_byte_nulo(self):
        with tempfile.TemporaryDirectory() as home:
            with self.assertRaises(PolicyError):
                guardar(home, "nulo.txt", b"abc\x00def")

    def test_rechaza_raw_no_utf8(self):
        with tempfile.TemporaryDirectory() as home:
            with self.assertRaises(PolicyError):
                guardar(home, "bin.txt", b"\xff\xfe\x80")

    def test_rechaza_secreto_clave_privada_pem_sin_exponer_valor(self):
        secreto = "-----BEGIN RSA PRIVATE KEY-----\nMIIEFAKEKEYCONTENT"  # publico-ok: clave falsa de prueba
        with tempfile.TemporaryDirectory() as home:
            with self.assertRaises(PolicyError) as ctx:
                guardar(home, "pem.txt", secreto.encode("utf-8"))
            self.assertNotIn(secreto, str(ctx.exception))

    def test_rechaza_secretos_api_sin_exponer_valor(self):
        secretos = [
            "AKIA" + "0" * 16,
            "ghp_" + "a" * 32,
            "sk-" + "b" * 24,
            "xoxb-" + "12345-fake",
        ]
        with tempfile.TemporaryDirectory() as home:
            for secreto in secretos:
                with self.subTest(secreto=secreto[:5]):
                    with self.assertRaises(PolicyError) as ctx:
                        guardar(home, "nota.txt", f"valor={secreto}\n".encode("utf-8"))
                    self.assertNotIn(secreto, str(ctx.exception))

    def test_ruta_sha_invalido_lanza_value_error(self):
        with tempfile.TemporaryDirectory() as home:
            for sha in ("", "abc", "g" * 16, "A" * 16, "0" * 15, "0" * 16 + "\n", None):
                with self.subTest(sha=sha):
                    with self.assertRaises(ValueError):
                        ruta(home, sha)

    def test_ruta_inexistente_lanza_lookup_error(self):
        with tempfile.TemporaryDirectory() as home:
            with self.assertRaises(LookupError):
                ruta(home, "0" * 16)

    def test_rutas_none_y_lista_vacia(self):
        with tempfile.TemporaryDirectory() as home:
            self.assertEqual(rutas(home, None), [])
            self.assertEqual(rutas(home, []), [])

    def test_rutas_quita_duplicados_y_conserva_orden(self):
        with tempfile.TemporaryDirectory() as home:
            m1 = guardar(home, "uno.txt", b"contenido uno")
            m2 = guardar(home, "dos.txt", b"contenido dos")
            s1, s2 = m1["sha256_16"], m2["sha256_16"]

            res = rutas(home, [s2, s1, s2, s1])
            self.assertEqual(
                res,
                [
                    Path(home) / "adjuntos" / s2 / "dos.txt",
                    Path(home) / "adjuntos" / s1 / "uno.txt",
                ],
            )

    def test_rutas_no_lista_o_excede_maximo_lanza_value_error(self):
        with tempfile.TemporaryDirectory() as home:
            with self.assertRaises(ValueError):
                rutas(home, ("0" * 16,))
            with self.assertRaises(ValueError):
                rutas(home, ["0" * 16] * (MAX_POR_CONSULTA + 1))


class TestMismoContenidoOtroNombre(unittest.TestCase):
    def test_reutiliza_el_primer_nombre(self):
        with tempfile.TemporaryDirectory() as home:
            r1 = guardar(home, "a.md", b"hola mundo")
            r2 = guardar(home, "b.md", b"hola mundo")
            self.assertEqual(r1["sha256_16"], r2["sha256_16"])
            self.assertEqual(r2["nombre"], "a.md")
            self.assertEqual(ruta(home, r1["sha256_16"]).name, "a.md")


if __name__ == "__main__":
    unittest.main()
