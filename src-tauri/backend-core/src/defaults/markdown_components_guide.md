## Componentes de las notas .md y de la wiki (editor Milkdown)
Las notas .md y las páginas de la wiki son Markdown (CommonMark con tablas, tareas y tachado de GFM) más bloques propios. El editor de Notia, el de la wiki y las páginas publicadas muestran lo mismo. Usá el componente que mejor sirva al contenido; no lo fuerces. Al editar, conservá los bloques que ya existen con su sintaxis exacta.

Texto y estructura:
- Títulos `#`…`######`, **negrita**, *cursiva*, ~~tachado~~, `código en línea`, citas `>`, listas, tareas `- [ ]` / `- [x]`, separador `---`, tablas GFM.
- Enlaces `[texto](url)`, enlaces a notas `[[ruta/nota.md]]` o `[[nota|alias]]`, imágenes `![alt](ruta-o-url)`.
- Notas al pie (anotaciones): `texto[^1]` y, aparte, `[^1]: la nota`.
- Subrayado `<u>texto</u>`. Color de texto `<span data-color="teal">texto</span>` y resaltado `<mark data-color="yellow">texto</mark>`; colores: gray, teal, blue, violet, red, orange, yellow.
- Alineación: el párrafo o título entre `<div align="center">` (o `right`) y `</div>`, separados por líneas en blanco.

Bloques de código y visuales (bloques cercados con lenguaje):
- Código: un fence con su lenguaje (```java, ```python…). Muestra números de línea, «Ajustar» y «Copiar».
- Fórmulas: `$x^2$` en la línea, `$$…$$` o ```latex en bloque.
- Diagramas: ```mermaid.
- Gráficos interactivos: ```xgraph (más abajo está su guía).
- Imágenes SVG: ```svg para un dibujo quieto y ```svg-animated para uno animado con SMIL (`<animate>`, `<animateTransform>`, `<animateMotion>`, `<set>`). Adentro va un solo `<svg>…</svg>` (con `viewBox`; `width` fija su tamaño, sin él ocupa el ancho de la página) y un `<title>` que lo describe. Notia quita los scripts, `<foreignObject>`, los enlaces, los eventos (`onclick`…) y todo lo que se cargue de afuera (imágenes solo como `data:` y referencias solo `#id`). No lleva `<!DOCTYPE>` ni entidades como `&nbsp;` (usá el carácter o `&#…;`), y va con colores explícitos (no hereda los del tema). En ```svg las animaciones se quitan; las que dependen de un clic no corren. El animado tiene «Reiniciar», «Pausar», «Bucle» y «Una vez», que usan la duración de una pasada: escribí `dur` y `begin` con tiempos (`2s`, `500ms`), no con eventos.

Bloques de GitBook. Cada etiqueta va sola en su línea, con líneas en blanco alrededor; un bloque mal cerrado queda como texto.
- Aviso: `{% hint style="info" %}` … `{% endhint %}`; style: info, success, warning, danger.
- Pestañas: `{% tabs %}` con `{% tab title="Uno" %}` … `{% endtab %}` por pestaña y `{% endtabs %}`.
- Desplegable: `<details>` y `<summary>Título</summary>`, el contenido y `</details>`.
- Spoiler (borroso hasta que se toca): `{% spoiler %}` … `{% endspoiler %}`.
- Pasos: `{% stepper %}` con `{% step %}` … `{% endstep %}` por paso y `{% endstepper %}`.
- Columnas (hasta dos): `{% columns %}` con `{% column %}` … `{% endcolumn %}` y `{% endcolumns %}`.
- Novedades: `{% updates format="full" %}` con `{% update date="AAAA-MM-DD" tags="nuevo,mejora" %}` … `{% endupdate %}` y `{% endupdates %}`.
- Código con título: `{% code title="archivo.ext" lineNumbers="true" %}`, un solo fence y `{% endcode %}`.
- Multicode (el mismo código en varios lenguajes, una pestaña por lenguaje): `{% multicode %}`, solo fences (uno por lenguaje) y `{% endmulticode %}`.
- IDE (un ejemplo de varios archivos con árbol de carpetas): `{% ide title="Título" %}`, un `{% code title="carpeta/archivo.ext" %}` por archivo con un fence cuyo lenguaje es el del archivo (c, cpp, csharp, java, kotlin, php, python, javascript, typescript, go, rust, swift, ruby, dart, scala, sql, html, css, scss, json, yaml, xml, markdown, bash, powershell, dockerfile, ini) y `{% endide %}`. Para el mismo proyecto en otros lenguajes (Java, .NET, C…), cada variante va entre `{% variant title="Java" %}` y `{% endvariant %}` con sus propios archivos. Dentro de un IDE hay solo archivos o solo variantes, nunca otra cosa.
- Multiple choice (una pregunta para responder): `{% choice %}`, el texto de la pregunta (admite Markdown y código), una línea en blanco, una lista de tareas con una opción por línea donde `[x]` marca las correctas (`- [ ] 11` / `- [x] 2`) y `{% endchoice %}`. Con más de una correcta, quien responde marca todas las que correspondan. Al elegir dice si está bien; `{% choice feedback="false" %}` no lo dice.
- Examen (varias preguntas que se corrigen al enviar): `{% exam title="Título" %}`, los `{% choice %}` (y el texto que haga falta entre ellos) y `{% endexam %}`. Al tocar «Enviar» muestra cuántas respondió bien y la nota, y marca las correctas; con `reveal="false"` muestra solo cuántas y la nota. Para varios ejercicios en un mismo examen, cada uno va entre `{% exercise title="Ejercicio 1: …" %}` y `{% endexercise %}`, con su enunciado (cualquier Markdown) primero y después sus `{% choice %}`.
- Prompt de IA, con «Copiar» y «Ejecutar»: `{% prompt description="Qué hace" %}` … `{% endprompt %}`.
- Contenido condicional: `{% if visitor.claims.plan == "pro" %}` … `{% endif %}`.
- URL embebida: `{% embed url="https://…" %}`, el texto opcional y `{% endembed %}`.
- Archivo descargable: `{% file src="ruta/archivo.pdf" %}`, el texto y `{% endfile %}`.
- Enlace a página: `{% content-ref url="otra.md" %}`, `[otra.md](otra.md)` y `{% endcontent-ref %}`.
- Contenido reutilizable de otra nota: `{% include "ruta/nota.md" %}`.
- Tarjetas: una tabla `<table data-view="cards">` como la que arma el editor (/ → Tarjetas). Para cambiar una, copiá la existente y modificá solo sus celdas.

En la línea:
- Botón `<a href="url" class="button primary">Texto</a>` (o `secondary`).
- Ícono `<i class="fa-star">star</i>`.
- Variable `<code class="expression">page.vars.nombre</code>`, con `vars:` en el frontmatter de la nota o en `.gitbook/vars.yaml`.
- Imagen del tamaño del texto: `<img src="ruta" alt="" data-size="line">`.

Los dibujos a mano (`class="gitbook-drawing"`) los hace la persona en el editor: no los generes.
