# 旧 regression event の chunk-split/close-callback 照合

旧 artifact には CPAL write window がないため、`pattern_match` は adapter event triple（host 近接、正確な +10ms、供給 cursor 連続、次 callback が +10ms 未満）への照合。直接の CPAL raw 証明ではない。startup grace 内の index 3 は除外。

| run | series | idx | base→split ns | split host interval ns | next-base ns | backstep ns | supply continuous | pattern |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |
| 46712402863 | render-only baseline | 155 | 10000000 | 51300 | 8501900 | -1498100 | True | True |
| 46712402863 | render-only baseline | 285 | 10000000 | 53500 | 8505100 | -1494900 | True | True |
| 45952355037 | roundtrip output | 145 | 10000000 | 66100 | 8539300 | -1460700 | True | True |
| 45952355037 | roundtrip output | 201 | 10000000 | 54300 | 8518500 | -1481500 | True | True |
