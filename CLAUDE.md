# Guía general de trabajo

Este archivo define cómo trabajar en el repositorio. No contiene información específica del producto, funcionalidades concretas ni decisiones de arquitectura. Esas definiciones pertenecen a `README-TECH.md`; las reglas de documentación pertenecen a `AGENTS-DOC.md`.

## Antes de editar

- Revisar `git status`; todo cambio preexistente pertenece a la persona usuaria y debe preservarse.
- Consultar `README.md`, `README-TECH.md` `FUNCIONALIDADES.md` `CHANGELOG.md` y `AGENTS-DOC.md` antes de modificar comportamiento relevante.
- Inspeccionar los módulos afectados, sus consumidores y sus pruebas.
- Identificar el contrato que cambia: interfaz, estado, formato persistido, API, evento, DTO o error.
- Buscar implementaciones existentes antes de crear una utilidad, hook, servicio o abstracción nueva.
- Confirmar el alcance y evitar acciones externas o destructivas no solicitadas.

## Principios de implementación

- Priorizar corrección, claridad y facilidad de depuración.
- Mantener cambios pequeños, enfocados y reversibles.
- Diseñar, implementar y revisar cada flujo para Windows y Android desde el inicio. Esto incluye el frontend, los comandos y adaptadores Rust del backend, la iteración de desarrollo y las diferencias de plataforma, permisos y ciclo de vida.
- Mantener las interfaces responsive para teléfonos y tabletas Android, además de las ventanas de Windows. Toda interacción esencial debe poder realizarse con toque y gestos de dedo adecuados en Android; no debe depender de mouse, hover, clic derecho, teclado físico ni precisión de puntero.
- Resolver la causa raíz sin ocultar errores ni alterar contratos sin justificación.
- Aplicar KISS, YAGNI y DRY con criterio; tolerar duplicación pequeña antes que una abstracción incorrecta.
- Mantener alta cohesión y bajo acoplamiento.
- Separar presentación, coordinación, dominio, persistencia e infraestructura según la arquitectura documentada en `README-TECH.md`.
- Usar nombres precisos, funciones cortas y efectos secundarios explícitos.
- Evitar código muerto, valores mágicos, casts amplios, estados imposibles y abstracciones de una sola implementación sin una frontera real.
- No editar artefactos generados, dependencias vendorizadas ni archivos derivados salvo solicitud explícita.

### Frontera obligatoria entre Rust y React

- El backend Rust es la única fuente de verdad y debe contener **toda la lógica de la aplicación**: dominio, casos de uso, validaciones, autorización, coordinación, persistencia, acceso a archivos, integraciones y decisiones dependientes de plataforma.
- El frontend React es exclusivamente una **cáscara visual**. Su responsabilidad se limita a renderizar datos, capturar interacciones, mantener estado efímero de presentación y llamar a los comandos o contratos tipados del backend Rust.
- React no debe implementar, duplicar ni usar como fallback reglas de negocio, validaciones autoritativas, acceso directo a persistencia o filesystem, transformaciones de dominio ni flujos de coordinación. Que una validación mejore la experiencia visual no reemplaza la validación obligatoria en Rust.
- Toda operación que consulte, derive o modifique estado de la aplicación debe exponerse desde Rust mediante un contrato explícito. El frontend envía intención y datos de entrada, y representa la respuesta, el progreso o el error devueltos por el backend; no decide el resultado de la operación.
- Los hooks, servicios y stores TypeScript pueden coordinar únicamente comportamiento de interfaz —por ejemplo, apertura de modales, selección visual, foco, carga y mensajes de error—, pero no convertirse en una segunda capa de aplicación.
- Al crear o modificar un flujo existente, mover a Rust cualquier lógica funcional detectada en React y evitar añadir lógica nueva en TypeScript. Las excepciones puramente visuales deben ser evidentes, locales y no afectar datos, permisos ni resultados funcionales.

### Reglas específicas para archivos y filesystem en Android

- Tratar las URI SAF `content://` como identificadores opacos: no normalizarlas como rutas, no colapsar sus barras, no decodificar ni reordenar sus segmentos y conservar la codificación recibida.
- Diferenciar siempre la URI raíz `tree` (`/tree/`) de la URI de documento (`/document/`). La raíz representa el grant de la biblioteca; las lecturas y escrituras deben resolver un documento hijo real mediante SAF. Nunca enviar una URI `tree`, una ruta lógica o una URI sintética al comando que abre un archivo.
- Mantener separadas la ruta lógica visible de la biblioteca y la URI SAF real. Los nodos Android pueden exponer la URI de documento como identificador; al abrir un archivo, conservar esa URI durante la vida de la pestaña y usarla también para guardar, sin reemplazar la ruta lógica usada por pestañas, enlaces, búsqueda o estado.
- Validar en el límite toda URI y toda ruta lógica: exigir `content://`, autoridad válida, grant de árbol cuando corresponda y segmentos sin `.`/`..`, separadores embebidos ni traversal. Comprobar que el destino pertenece al árbol autorizado; nunca usar la raíz como fallback para una ruta anidada desconocida.
- Centralizar la resolución Android en los adaptadores SAF. Las cachés de ruta lógica a URI deben tener límite, invalidarse después de crear, renombrar, mover o eliminar, y descartar resultados obsoletos; preferir resolución lazy por subárbol y consultas acotadas frente a reconstrucciones recursivas completas.
- Solicitar y conservar permisos SAF de lectura y escritura cuando se selecciona una biblioteca. Traducir la revocación (`SecurityException`), cancelación, suspensión y pérdida de foco en errores recuperables que permitan volver a seleccionar la biblioteca; no ocultar el error ni continuar con una URI vacía.
- Mantener contratos explícitos entre frontend, Rust y Kotlin para `directoryUri`, URI de documento y rutas lógicas. Si existe una fuente Kotlin y una copia Android generada, verificar su sincronización mediante el mecanismo del proyecto y no editar la copia manualmente salvo solicitud explícita.
- No registrar URI completas, grants, tokens ni contenido privado. Los diagnósticos solo pueden indicar presencia, tipo, autoridad anonimizada o longitudes seguras.
- Incorporar regresiones para preservar URI `content://`, distinguir tree/document, resolver archivos abiertos desde el árbol, guardar usando la URI real, invalidar cachés y manejar permisos revocados o URI inválidas.

## Interfaz y experiencia de usuario

- Usar componentes funcionales, estado local cuando sea suficiente y estado compartido solo cuando exista una necesidad real.
- Respetar las reglas del framework, las dependencias reales de efectos y la serialización del estado global.
- Diseñar estados de carga, error, vacío, éxito, deshabilitado, foco y cancelación.
- Mantener HTML semántico, labels accesibles, foco visible y navegación completa por teclado.
- Toda acción esencial debe tener una alternativa visible para touch y no depender exclusivamente de hover, menú contextual, rueda, precisión del cursor o teclado físico.
- Verificar tamaños reducidos, textos largos, zoom, orientación, split-screen y teclado virtual cuando correspondan.

### Paleta de colores obligatoria

Toda la interfaz usa exclusivamente esta paleta. Los colores se aplican mediante los tokens CSS de cada tema (`.notia-app-shell` para el oscuro, `.notia-theme-light` para el claro y `.notia-theme-cyberpunk` para el Cyberpunk); no agregar colores fuera de la paleta ni valores escritos a mano cuando exista un token. Los colores semánticos de error, grabación o calendario solo se conservan cuando no tienen equivalente en la paleta.

| Rol | Tema oscuro | Tema claro | Tema Cyberpunk |
|---|---|---|---|
| Fondo general (Ink / Página) | `#0F1420` | `#EEF1F6` (gris azulado frío, no blanco puro) | `#0B0608` (casi negro con tinte rojo) |
| Panel (columnas) | `#161D2E` | `#F7F9FC` | `#140A0D` |
| Panel elevado (tarjetas, encabezados de columna) | `#1B2438` | `#FFFFFF` | `#1E0E13` |
| Hairline (bordes y divisores) | `#29334A` | `#DCE1EA` | `#3D1A22` (fuerte: `#5A1E2A`) |
| Texto primario | `#EDF0F5` | `#16202E` | `#F5E6E8` |
| Texto muted | `#8892A6` | `#6B7686` | `#A07A82` |
| Teal (marca y acción principal) | `#4FD1C5` | `#0D9488` (más oscuro porque `#4FD1C5` no cumple contraste sobre blanco) | `#FF003C` (rojo neón; el foco usa cian `#00F0FF`) |

Chips de prioridad de las tarjetas (fondo del chip con el mismo color al ~18% en oscuro y al ~10% en claro):

| Prioridad | Tema oscuro | Tema claro | Tema Cyberpunk |
|---|---|---|---|
| Atrasado | `#F28CB1` (rosa) | `#DB2777` | `#FF2CDF` (magenta) |
| Urgente | `#FF6B6B` (coral) | `#DC2626` | `#FF5C33` (rojo anaranjado) |
| Alta | `#FFB86B` (ámbar) | `#D97706` | `#FCEE0A` (amarillo) |
| Media | `#6C8EFF` (periwinkle) | `#3B5FE0` | `#00F0FF` (cian) |
| Baja | `#6FCF97` (verde salvia) | `#16A34A` | `#2BFF88` (verde neón) |

Acentos de estado de Task Manager (franja superior de 3px de la columna y chip de estado):

| Estado | Tema oscuro | Tema claro | Tema Cyberpunk |
|---|---|---|---|
| Pendiente | `#FFB86B` | `#D97706` | `#FCEE0A` |
| En progreso | `#4FD1C5` | `#0D9488` | `#FF003C` |
| Bloqueado | `#FF6B6B` | `#DC2626` | `#FF5C33` |
| Completado | `#6FCF97` | `#16A34A` | `#2BFF88` |
| Cancelado | `#64748B` (slate neutro) | `#64748B` | `#6E5A61` |

### Tablero publicado del Task Manager

- El tablero publicado debe ser exactamente igual al Task Manager de la app, tanto en funciones como en vista.
- Todo cambio de funciones o de vista en el Task Manager se aplica también al tablero publicado en el mismo desarrollo, y viceversa. No se permiten diferencias entre ambos salvo las que imponga la plataforma; esas deben quedar documentadas en `README-TECH.md`.
- Excepción: el usuario invitado del tablero publicado trabaja solo sobre los tableros publicados y no puede crear, editar ni eliminar tableros. Esas acciones no se muestran en la publicación y Rust las rechaza.

### Elementos del editor Markdown y la wiki pública

- Todo elemento, bloque o cambio del editor Markdown (Milkdown) se implementa en el mismo desarrollo para los editores `.md` de Notia y para la wiki pública: el editor del Owner y las páginas que lee el público (HTML que escribe Rust y su script de página).
- Ambos deben leer y escribir la misma sintaxis en la nota y mostrar el elemento con las mismas funciones. Las diferencias que imponga la plataforma se documentan en `README-TECH.md`.

## Documentación obligatoria

Después de cada desarrollo, funcionalidad, bugfix, refactor o cambio de contrato:

- Seguir el flujo definido en `AGENTS-DOC.md`.
- Actualizar `README-TECH.md` con el estado técnico real y `README.md` cuando cambie el comportamiento visible.
- Actualizar `FUNCIONALIDADES.md` si cambia el inventario de capacidades.
- Agregar una línea a `CHANGELOG.md` con fecha, hora, zona horaria y una explicación breve.
- Dejar constancia de validaciones ejecutadas y pendientes.
