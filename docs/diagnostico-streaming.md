# Como conferir uma sonda de latência do streaming

O teste descrito em [Motores locais](motores-locais.md#5-diferencie-a-entrega-incremental-de-uma-resposta-apenas-rápida)
prova que o Chat publica texto antes de receber toda a resposta. O roteiro abaixo é outro teste:
confere se o seu **método de observação** distingue as etapas antes de comparar duas versões.

| Marca JSON | O instante a observar | O que não vale como substituto |
| --- | --- | --- |
| `send` | Aceite do envio pela aplicação | Abrir o Chat ou começar a digitar |
| `sse_text` | Cliente terminou de ler e decodificar o primeiro evento SSE que contém o trecho sintético esperado | Primeiro byte HTTP, cabeçalho, evento vazio ou texto de raciocínio |
| `app_text` | Campo que alimenta o corpo da resposta recebeu esse mesmo trecho | Publicação de `Event::Chunk` pelo Chat, antes de a interface consumir o evento |
| `pixel_text` | Observação posterior confirmou mudança nos pixels do trecho na área da resposta | Mudança do rótulo de atividade, cursor, relógio ou mera atualização do objeto Slint |

O validador não captura a tela, não conversa com um motor e não mede a GPU. Para obter marcas,
instrumente uma cópia de teste ou um observador separado. Utilize um perfil descartável com uma
resposta artificial de prefixo único. Restrinja qualquer observação de pixels ao corpo da resposta
numa janela de teste. Use um único relógio monotônico por execução, em microssegundos, para todas
as marcas; não subtraia um timestamp de servidor do relógio do cliente. Não precisa ter o mesmo
zero entre execuções. Se a captura só delimitar um intervalo entre duas amostras, preserve essa
resolução nas evidências e inclua a incerteza na tolerância. Uma renderização sob demanda não
prova o instante de apresentação no monitor. Se não observou pixels, declare `apply` ou `sse`
e deixe as marcas posteriores em `null`.

## Verifique os controles antes do comparativo

1. Fixe por escrito a última camada observada (`through`), o atraso, a tolerância e a quantidade de pares. As camadas
   são `sse` (aceite → conteúdo SSE), `apply` (conteúdo SSE → conteúdo aplicado) e
   `paint` (conteúdo aplicado → pixels observados). Use atraso maior que duas vezes a
   tolerância. Não acrescente simplesmente o atraso às marcas exportadas.
2. Faça um controle nulo **A/A** (`aa`): A e B são a mesma versão, entrada, fixture e
   método, sem atraso extra. Depois faça um controle **com atraso para cada camada observada**
   (`delay_by_stage`): em cada série o braço A mantém a mesma configuração; no braço B a
   fixture deve retardar fisicamente só a transição que dá nome à série. Por exemplo, a fixture pode segurar o primeiro `data:` com texto; isso
   testa a etapa `sse`. Um atraso no observador de pixels não prova um atraso na aplicação.
   Confirme que as demais etapas observadas não mudaram. Não atribua efeitos sobre um fluxo
   real se o controle exercita apenas seu simulador.
3. Alterne AB/BA em cada controle, mantendo `first` e `second` na ordem executada.
   Use de 4 a 40 pares, em quantidade par e previamente escolhida. Preserve ensaios
   inválidos à parte; não os substitua por pares favoráveis. O validador exige todos os
   pares previstos e rejeita marca obrigatória ausente ou incoerente. Separe aquecimentos.
4. O controle aceita cada etapa quando a mediana do delta B−A e pelo menos 75% dos pares
   estão dentro da tolerância. Para A/A o delta esperado é zero; com atraso, só a
   transição escolhida deve apresentar o atraso declarado. Confira também o maior erro
   absoluto e os pares individuais. Passar significa apenas que a sonda passou nos
   controles declarados, não que a mudança do aplicativo melhorou seu desempenho.

Execute na raiz do repositório, com Python 3.9 ou superior (somente biblioteca padrão):

```powershell
# Exemplo artificial: apenas exercita o analisador, não cronometra o Bobo.
python tools/streaming_controls.py --exemplo paint | Set-Content -Encoding utf8 controles-exemplo.json
python tools/streaming_controls.py --validar controles-exemplo.json
python -B -m unittest discover -s tools -p "test_streaming_controls.py"
```

Substitua o exemplo por um arquivo com as marcas conforme o protocolo. O validador
imprime deltas e as etapas não medidas; códigos de saída: 0 controles aprovados, 1 controles
reprovados, 2 entrada inválida. Exporte apenas os tempos e etiquetas de etapas, sem prompts,
respostas, caminhos, credenciais ou IDs. Numa comparação entre versões, documente também
quantidade de avanços, conclusão íntegra, cancelamento e conteúdo equivalente. Uma sonda
aprovada não é uma qualificação automática para lançamento.

