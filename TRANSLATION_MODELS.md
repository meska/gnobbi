# Translation models

Gnobbi translates transcripts and messages on the device, with models from the [OPUS-MT](https://github.com/Helsinki-NLP/Opus-MT) project, run by [CTranslate2](https://github.com/OpenNMT/CTranslate2). The app has a catalogue of eight language pairs, downloaded only when you ask. You can also load your own model for any pair of its 16 languages.

This page explains how to get an OPUS-MT model, convert it, pack it, and load it. The commands in sections 2 and 4 were run with the versions listed there. Nothing on this page publishes a model.

1. [Where to find OPUS-MT models](#1-where-to-find-opus-mt-models)
2. [Convert to CTranslate2 int8](#2-convert-to-ctranslate2-int8)
3. [Pack the zip](#3-pack-the-zip)
4. [Test the pack](#4-test-the-pack)
5. [Load a model in Gnobbi](#5-load-a-model-in-gnobbi)
6. [Limits](#6-limits)
7. [Licences](#7-licences)
8. [Speech models (ggml)](#8-speech-models-ggml)
9. [Contribute a model](#9-contribute-a-model)
10. [Common problems](#10-common-problems)

## 1. Where to find OPUS-MT models

The models are on Hugging Face, in the [Helsinki-NLP](https://huggingface.co/Helsinki-NLP) organisation. They are named `opus-mt-<source>-<target>`: for example [`opus-mt-en-nl`](https://huggingface.co/Helsinki-NLP/opus-mt-en-nl) translates English into Dutch. Not every pair exists, so check the organisation first.

- The licence is in the `license:` field at the top of the model card.
- Pin a commit when you convert, so that the same steps always give the same files. The commit is the part after `/tree/` in the model page's URL, for example `426e629e4f3ce6be689b0cf9504ecd0ff8b7e7de` for `opus-mt-en-nl`.
- Only the MarianMT models that OPUS-MT publishes were converted for this page. Other architectures are not covered.

The catalogue pairs and their licences are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), with the full commit of each one:

| Pair | Licence |
|---|---|
| it-en, en-it, fr-en, en-fr, de-en, es-en, en-es | Apache-2.0 |
| en-de | CC-BY-4.0 |

## 2. Convert to CTranslate2 int8

The commands need [uv](https://docs.astral.sh/uv/getting-started/installation/), `curl`, `zip` and `unzip` (with `zipinfo`), on macOS or Linux. On Debian or Ubuntu, `curl`, `zip` and `unzip` come from `apt install curl zip unzip`; a minimal system may not have them.

The example converts `opus-mt-en-nl` at commit `426e629e4f3ce6be689b0cf9504ecd0ff8b7e7de` into a pack that is not in the catalogue. Save this as `build_pack.sh` in an empty folder and run `bash build_pack.sh`:

```sh
#!/bin/bash
set -euo pipefail
REV=426e629e4f3ce6be689b0cf9504ecd0ff8b7e7de

uv venv --python 3.12 venv
uv pip install --python venv/bin/python 'ctranslate2==4.4.0' 'transformers==4.46.3' 'torch==2.5.1' sentencepiece 'numpy<2' 'huggingface_hub<0.30'

venv/bin/python -c "from huggingface_hub import snapshot_download; snapshot_download('Helsinki-NLP/opus-mt-en-nl', revision='$REV', local_dir='opus-mt-en-nl-src', allow_patterns=['*.json', '*.spm', 'pytorch_model.bin', 'README.md'])"

venv/bin/ct2-transformers-converter --model opus-mt-en-nl-src --output_dir ct2/opus-mt-en-nl --quantization int8 --copy_files source.spm target.spm

mkdir pack
cp ct2/opus-mt-en-nl/model.bin ct2/opus-mt-en-nl/config.json ct2/opus-mt-en-nl/shared_vocabulary.json ct2/opus-mt-en-nl/source.spm ct2/opus-mt-en-nl/target.spm pack/
curl -sSfL -o pack/LICENSE https://www.apache.org/licenses/LICENSE-2.0.txt
cat > pack/NOTICE <<'EOF'
OPUS-MT en-nl by the Language Technology Research Group at the University of Helsinki (Helsinki-NLP).
Source: https://huggingface.co/Helsinki-NLP/opus-mt-en-nl/tree/426e629e4f3ce6be689b0cf9504ecd0ff8b7e7de
Licence: Apache-2.0 (see LICENSE). Provided as is, without warranties.
Modified: converted to the CTranslate2 format and quantized to int8.
Reference: J. Tiedemann and S. Thottingal, "OPUS-MT - Building open translation services for the World", EAMT 2020.
EOF
(cd pack && zip -X -j -q ../opus-mt-en-nl-ct2-int8.zip model.bin config.json shared_vocabulary.json source.spm target.spm LICENSE NOTICE)
zipinfo opus-mt-en-nl-ct2-int8.zip
```

Versions used for this run: macOS 27.3 (Apple silicon), uv 0.13.10, Python 3.12.16, CTranslate2 4.4.0, transformers 4.46.3, torch 2.5.1, sentencepiece 0.2.3, huggingface_hub 0.29.3.

- The converter is pinned to CTranslate2 4.4.0. With 4.9.2 and this transformers version the conversion stops with `MarianMTModel.__init__() got an unexpected keyword argument 'dtype'`.
- The app runs CTranslate2 4.9.2 (bundled in `vendor/ct2rs-sys-0.12.0`). Section 4 tests the pack with that version.
- `--quantization int8` is the quantisation of every catalogue pack.

The converter writes these files (sizes in bytes):

| File | Size |
|---|---|
| `model.bin` | 80,621,675 |
| `shared_vocabulary.json` | 1,336,177 |
| `target.spm` | 813,866 |
| `source.spm` | 789,525 |
| `config.json` | 223 |

## 3. Pack the zip

The app reads exactly seven files, by name, from the root of the zip:

| File | Content |
|---|---|
| `model.bin` | the CTranslate2 model (weights) |
| `config.json` | the converter's configuration |
| `shared_vocabulary.json` | the vocabulary: a JSON list of words |
| `source.spm` | SentencePiece model for the source language |
| `target.spm` | SentencePiece model for the target language |
| `LICENSE` | the full text of the model's licence |
| `NOTICE` | the source, the licence and the attribution |

Rules:

- Exactly seven entries, at the root. No folder names before the files, no extra files, no folder entries.
- Names are case-sensitive. Order inside the zip does not matter.
- Use `zip -X -j` as in section 2. `zip -r` adds folders, and the macOS Finder "Compress" adds a `__MACOSX` folder: both are refused.
- The app checks that `LICENSE` and `NOTICE` exist. It does not read their content, but the licence requires the text and the attribution, so include them.

Check the result before you load it:

```sh
zipinfo -1 opus-mt-en-nl-ct2-int8.zip
```

It must print the seven names above and nothing else. The example zip is 68,332,518 bytes, with 83,573,286 bytes once unpacked.

## 4. Test the pack

The test runs the pack with CTranslate2 4.9.2 and sentencepiece, the same runtime as the app. Save this as `try_pack.py`:

```python
# Translates sentences with an unpacked pack: python3 try_pack.py <folder> "sentence" ...
import sys
import ctranslate2
import sentencepiece as spm

folder, sentences = sys.argv[1], sys.argv[2:]
source = spm.SentencePieceProcessor(model_file=f"{folder}/source.spm")
target = spm.SentencePieceProcessor(model_file=f"{folder}/target.spm")
translator = ctranslate2.Translator(folder, device="cpu")
for s in sentences:
    out = translator.translate_batch([source.encode(s, out_type=str) + ["</s>"]])[0].hypotheses[0]
    print(f"{s} -> {target.decode(out)}")
```

Run it:

```sh
uv venv --python 3.12 run
uv pip install --python run/bin/python 'ctranslate2==4.9.2' sentencepiece 'numpy<2'
unzip -q opus-mt-en-nl-ct2-int8.zip -d unpacked
run/bin/python try_pack.py unpacked "The weather is nice today." "Can we meet tomorrow at eight o'clock?" "Thank you very much for your help."
```

Output (real run):

```
The weather is nice today. -> Het weer is mooi vandaag.
Can we meet tomorrow at eight o'clock? -> Kunnen we morgen om acht uur afspreken?
Thank you very much for your help. -> Bedankt voor uw hulp.
```

This test does not replace the app's own check. It shows that the files are a working model.

## 5. Load a model in Gnobbi

1. Open **Settings › Transcription and translation**.
2. In the **Translation** section, choose **From language** and **To language**. They must be different.
3. Press **Load from file** and choose the zip.
4. The app checks the file: first its structure, then it loads the model and translates a test sentence. If both pass, the pair appears as `<From> → <To> · From file · <size> MB`.
5. **Delete** on that row removes the model. The catalogue model for that pair, if there is one, comes back.

Behaviour:

- A new file for a pair replaces the previous own model of that pair.
- Own models belong to the device, so every account on the device uses them.
- A pair works in one direction only. `en-nl` does not give `nl-en`.
- If there is no model for a pair, the app goes through English when both legs exist. For example, Italian → Dutch uses `it-en` then `en-nl`. Dutch → Italian needs `nl-en` and `en-it`.
- Translation happens on the device. Text is not sent anywhere.

## 6. Limits

- **Size.** The zip may be at most 1536 MiB on desktop and 600 MiB on phones. Each file except `model.bin` may be at most 32 MiB. The unpacked files count against the same limit.
- **Memory.** A loaded model takes about 100 MB. The app keeps at most two loaded and drops them after 30 seconds without a translation. If the free memory is too low, the import says so.
- **Text.** Text is split into sentences, and a sentence longer than 60 words is split into pieces. Each piece is translated on its own, so the context of neighbouring sentences is lost.
- **Kept as they are.** Links, `@mentions`, `#hashtags`, `!` and `/` commands, code between backticks, emoji and line breaks are not translated.
- **Quality.** These are automatic translations of the OPUS-MT models. They are not reviewed by a person, and they are weaker on informal or domain-specific text.
- **Languages.** Sixteen languages: Italian, English, French, German, Spanish, Arabic, Chinese, Hindi, Japanese, Korean, Dutch, Portuguese, Russian, Swedish, Turkish and Vietnamese.
- **Platforms.** Translation is compiled into the release builds of macOS, iOS, Windows, Linux and Android (see `.github/workflows/release.yml`). The local helper `packaging/android/build-apk.sh` builds without it. Own models have not been tested on real phones, nor on the macOS and Windows builds.
- **Checks.** The app accepts what the OPUS-MT converter writes (`crates/matrix-engine/src/translate_check.rs`). It does not check the quality or the licence of your model.

## 7. Licences

- **OPUS-MT models.** The licence is the one in the model card: Apache-2.0 for most pairs, CC-BY-4.0 for en-de. The training data of OPUS has its own terms, which this page does not check.
- **CTranslate2:** MIT, copyright SYSTRAN.
- **SentencePiece:** Apache-2.0, copyright Google.
- **Your own converted model** keeps the licence and the attribution of the original. Put the licence text in `LICENSE` and the attribution in `NOTICE`, as in section 3.

Full texts and attributions: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## 8. Speech models (ggml)

Speech-to-text uses Whisper models in ggml format. They work like the translation models: the app has a catalogue, and you can load your own file.

- **Catalogue.** `ggml-base-q5_1` (the default), `ggml-small-q5_1` and `ggml-large-v3-turbo-q5_0`, from [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp) at commit `5359861c739e955e79d9a303bcbc70fb988958b1`. Each file is checked against its SHA-256 before use. Example: `ggml-base-q5_1.bin` has SHA-256 `422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898` and 59,707,625 bytes.
- **Own file.** Choose **Load from file** under **Model** in **Settings › Transcription and translation**, in the Transcription section. The file is copied into the app's models folder. A new own file replaces the previous one.
- **What the app checks.** The file must start with the ggml magic `lmgg`, and its header must match one of the Whisper size classes (tiny, base, small, medium, large). The app reads the whole file and checks each tensor, so a cut or padded file is refused before Whisper reads it.
- **Size.** Same limits as section 6: 1536 MiB on desktop, 600 MiB on phones. Whisper keeps the whole model in memory.
- **Not covered here.** Converting original Whisper weights to ggml. Follow the instructions of [whisper.cpp](https://github.com/ggml-org/whisper.cpp); this page has not run them.

## 9. Contribute a model

Your own models need no pull request: load them as in section 5.

To propose a pair for the catalogue, open the [translation model form](https://github.com/meska/gnobbi/issues/new?template=translation-model.yml). This process covers translation models only (sections 1 to 4). Speech models (section 8) are not accepted through it.

Do not attach the zip to the issue: it is too large. Give a public download link. The form asks for the values checked below.

### Acceptance criteria

A proposal is verified only if all of these hold:

1. **Licence allows redistribution.** The licence is Apache-2.0, MIT, BSD-2-Clause, BSD-3-Clause or CC-BY-4.0, with attribution kept. Any other licence is reviewed by the maintainers and refused if it forbids redistribution, for example non-commercial or research-only terms.
2. **Source is pinned.** The model is an OPUS-MT model from Helsinki-NLP, cited with its URL and its full 40-character commit, and converted from that commit (section 2).
3. **Pair is valid.** Both languages are among the sixteen in section 6, they differ, and the pair is not already in the catalogue unless the issue proposes its replacement.
4. **Format follows section 3.** Exactly seven files at the root of the zip, names case-sensitive, no folders, no `__MACOSX`. `LICENSE` holds the full licence text; `NOTICE` holds the source, the licence, the modification and the attribution. The size limits of section 6 hold.
5. **Checksums match.** The maintainers recompute the zip's SHA-256 and byte size from the downloaded file, and the folder hash from the seven unpacked files (script below). All three must equal the values in the issue.
6. **Quality proof is reproducible.** Running the commands with the versions in the issue gives the same folder hash, or the issue explains the difference. `try_pack.py` (section 4), run with the stated CTranslate2 and sentencepiece versions, gives the translations in the issue for the sentences given.
7. **The app accepts it.** Load from file (section 5) accepts the zip.
8. **The link works.** The download link is public HTTPS, needs no login, and stays up until the file is published.

### How a model is published

1. The maintainers check the criteria and answer on the issue. A refused proposal gets the reason.
2. On acceptance, the maintainers download the zip and publish it as an asset of a release in [meska/gnobbi-models](https://github.com/meska/gnobbi-models). They choose the release tag; the URL in the app must match it. Contributors do not upload files there.
3. Then a pull request adds the entry to `crates/matrix-desktop/src/models.rs` (`id`, `license`, `url`, `size`, `sha256`, and the folder hash `tree_sha256`) and the licence line to [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

The app downloads catalogue translation models only from `github.com/meska/gnobbi-models/releases/download/` (checked in `crates/matrix-desktop/src/models.rs`), so a zip hosted anywhere else cannot be in the catalogue.

The folder hash is computed over the seven files, in the order above. Save this as `tree_sha256.py` and run `python3 tree_sha256.py <folder with the seven files>`. The catalogue value of `opus-mt-it-en` is reproduced by it:

```python
# Folder identity used by the app: SHA-256 over, for each file in order, its name, its length (u64 LE) and its bytes.
import hashlib, pathlib, sys
NAMES = ["model.bin", "config.json", "shared_vocabulary.json", "source.spm", "target.spm", "LICENSE", "NOTICE"]
h = hashlib.sha256()
for name in NAMES:
    data = (pathlib.Path(sys.argv[1]) / name).read_bytes()
    h.update(name.encode()); h.update(len(data).to_bytes(8, "little")); h.update(data)
print(h.hexdigest())
```

## 10. Common problems

| Message | Cause | Fix |
|---|---|---|
| Invalid model | Not exactly seven files at the root, a name is wrong, a file is in a folder, the zip has `__MACOSX`, a file is damaged, or the model does not load and translate | Pack again with `zip -X -j` (section 3) and check with `zipinfo -1` |
| Model too large | The zip is over 1536 MiB (600 MiB on phones), or a file other than `model.bin` is over 32 MiB | Use a smaller model or a single pair |
| Not enough space | The disk is full | Free space and import again |
| Not enough memory | The device has too little free memory for the model | Close other apps and import again |
| Translation is not offered between two languages | Neither direct nor through English is possible | Add the missing pair, for example `nl-en` |
