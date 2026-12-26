---
title: 途中経過の表示の見た目と操作を作り直す(高さ、透過、ドラッグ、処理中の動き)
status: Done
assignee: ''
reviewer: ''
planned_start: '2026-12-12 22:00'
planned_end: '2026-12-12 23:00'
actual_start: '2026-12-12 21:23'
actual_end: '2026-12-12 22:33'
dependencies: []
size: 8
---
# 途中経過の表示の見た目と操作を作り直す

残っていた 3 件を入れた。不透明度 100% で背景が完全に不透明になり(透けていたのは、ウィンドウ全体の不透明度と背景の色の不透明度 78% の二重がけのため)、メニューバー表示の不透明度はスライダー 1 行になり、位置は画面の 9 箇所に吸い付く。背景の不透明度と 9 箇所の位置は実際のウィンドウで測って確かめた。メニューのスライダーの見え方と操作、実際に話したときの伸び方は未確認。次にすること: 下の「起動し直す手順」で今の Fluo を新しい版に替え、「実機で確かめる手順」の 6・7・8・10・11 を試して結果を知らせてください。

## 目的

画面に重ねる途中経過の表示(HUD)を、話した内容が認識され処理されていると分かる、控えめで見栄えのよいものにする。作ったのは [録音中に途中経過の表示を出す(方式 A)](/tk7776npl5)。

## 結果

- 高さ: 行が増えると高くなる。上限は 6 行(画面の使える範囲の高さの 4 割が先に来ればそこまで)で、超える分は先頭を「…」にして末尾を見せる。幅の上限は利用者の依頼で 640 の 7 割の 448 ポイント(13 ポイントの文字で 1 行約 31 字)にし、狭い画面ではその幅に合わせる。
- 話し続けると伸びる: 途中経過は録音の始めから伸び続けるようにした(下の「2 行より伸びなかった原因」)。
- 9 箇所に吸い付く: 位置は画面の使える範囲(メニューバーと Dock を除く)の端から 24 ポイント内側の 9 箇所のどれか。離すと、マウスのある画面の 9 箇所のうち、表示の中心に一番近い箇所へ動いて吸い付き、箇所の名前(例: `top-right`)と画面の番号をデータのディレクトリの `preview-position.txt` に書く。次回は覚えた画面がつながっていればその画面、なければ入力を受けているアプリの画面の同じ箇所に出す。前の版で書いた割合 2 つのファイルは、近い箇所に読み替える。
- 伸びる向き: 下の段は下端を、上の段は上端を、中央の段は上下の中央を保って伸びる。実際のウィンドウ(使える範囲 3840 x 2130)で 9 箇所に 1 行と 6 行を出して測り、上の段は上端が 2106 のまま、下の段は下端が 24 のまま、中央の段は上下に 40 ずつ伸び、どれも範囲の中に収まった。
- はみ出さない: 箇所に置いても入りきらなければ範囲の中へ寄せる。出している間に画面の大きさが変わったとき(待ち受けのたびに確かめる)、別の大きさの画面で出したときも同じ箇所に置き直す。
- 見た目: 影をやめ、暗い単色の角丸の板に細い明るい縁、13 ポイントの文字。左端に印の欄を置いた。
- 上下の中央: 文字は板の上下の中央に置き、印は 1 行なら板の中央、2 行以上なら 1 行目の中央にそろえる。印は印そのものの高さで測って置く。文字と印を板(`NSBox`)の中ではなく、何もしない土台に載せるようにした。上に寄っていたのは、板の中身の余白の分だけ文字がずれていたためと見ているが、実機では確かめていない。
- 透過: 設定の値(0〜100)をそのまま背景の板の色の不透明度にし、ウィンドウ全体は薄めない。100% で裏はまったく見えず、下げると板だけが薄くなる。文字と印は薄めない。既定は 40%。設定ファイルの `[preview]` の `opacity` で替えられ、保存すると読み直す。下限は 10 から 0 に広げた(「0〜100 の値がそのまま」の依頼に合わせた)。途中経過・処理中・コピーの知らせの 3 つで、実際のウィンドウの板の 1 点を読み、100・80・40・0% でその点の不透明度が 1.00・0.80・0.40・0.00、ウィンドウ全体は 1.00 であることを確かめた。
- メニューバー表示のスライダー: LLM 整形の項目の下の 1 行に、題「Preview Opacity」と今の値(「40%」)、その下に 0〜100% のスライダーを置いた(5 項目は消した)。動かしているあいだは途中経過の表示に見本「Preview Opacity 60% — this is how the live transcript looks」を出して板の不透明度をすぐ替え、最後に動かしてから 1.5 秒で見本を消す(録音中や処理中なら、その表示の板が変わる)。離した値だけを設定ファイルの `[preview]` の `opacity` に書き戻す(ほかの項目と注釈はそのまま)。設定ファイルで替えた値は、一覧を作り直さずにスライダーと % へ合わせる(開いている一覧を閉じない)。[セットアップの簡易性](/swe7jon9yb) のメニューバー表示の項目の表も直した。
- 処理中の動き: 「Processing」の後ろに 3 つの点を出し、濃い点が 1.2 秒で左から右へ流れる。印も脈打つ。録音中の赤い印は 1.6 秒の周期でゆっくり脈打つ。
- 英語の文言: 「Listening…」「Processing」。[Fluo(音声入力の整形・貼り付けツール)](/sv1yhpgsrx) の「途中経過の表示」を合わせて直した。用語集の「つまみ」は廃止に合わせて消した。

## 不透明度 100% でも透けた原因

結論: 不透明度が 2 か所に掛かっていたため。設定の値はウィンドウ全体の不透明度に当て、そのうえ背景の板の色を不透明度 78% に固定していた。100% にしてもウィンドウ全体が 1 になるだけで、板は 78% のまま裏が透けていた(40% のときは 0.4 x 0.78 で約 31%)。

- 背景の素材のぼかしや半透明: 使っていない。板は単色の塗りだけである。
- 色の透明度との二重がけ: これが原因。
- ウィンドウ全体の透明度: 設定の値を当てていたので、文字と印も一緒に薄くなっていた。

直し方: ウィンドウ全体の不透明度は 1 に固定し、設定の値を板の色の不透明度にだけ当てる。メニューのスライダーも設定ファイルも同じ値を同じ所に当てるので、どちらから替えても同じになる。コピーの知らせも同じ板を使うので同じ扱いになる。

## メニューにスライダーを置いた方法

メニューバー表示の一覧は外部のライブラリで作っており、そのままではスライダーの行を作れない。一覧を作った後に、OS の一覧の該当する行へスライダーを載せた表示を差し込んだ。値は待ち受けのたび(25 ミリ秒ごと、一覧を開いているあいだも回る)に読み、マウスのボタンを離したら書き戻す。行を差し込めることは確かめたが、一覧を開いたときの見え方と、動かしたときの見本の出方は実機で確かめていない(手順 10)。

## 2 行より伸びなかった原因

結論: ウィンドウの側ではなく、途中の音声認識が録音の末尾 29 秒だけを書き起こしていたため。途中経過は「いまから 29 秒前より後の分」に置き換わり続けるので、話し続けても長さが 29 秒ぶんで頭打ちになる。前の幅(640 ポイント、1 行約 45 字)で、間を置きながら話した 29 秒ぶんはおよそ 2〜3 行にあたる。

- 行数の計算とウィンドウの大きさの更新: 問題なし。実際のウィンドウに文字数を増やしながら渡して測ると、板の高さは 34 → 50 → 66 → 82 → 98 → 114 ポイントと 1 行ずつ伸び、6 行(114 ポイント)で止まった(幅 448 ポイントで 40〜200 字)。
- 文字列の切り詰め: 問題なし。測る前に残すのは 600 字で、6 行(約 190 字)より多い。
- 途中の音声認識が返す長さ: これが原因。1 回に渡す録音を末尾 29 秒に限っていた(音声認識モデルが 1 回に扱える長さ)。

直し方: 書き起こす範囲の始まりから 18 秒以上たって始めた回の途中経過を確定に繰り入れ、範囲の始まりをその回を始めた時刻へ進める。次の回からはその後の録音だけを書き起こし、繰り入れた分の後ろにつなぐ。1 回に渡す長さは 29 秒以内のままなので、途中の音声認識の重さは変わらない。つなぎ目で語が切れると、その語が崩れたり重なったりすることがあるが、途中経過は貼り付ける文に使わないので受け入れた。繰り入れとつなぎ方は、時刻を進めながら途中経過を渡す確かめで、29 秒を超えても先頭が残り伸び続けることを確かめた。読み上げで合成した約 55 秒の発話を実際の音声認識に流す確かめは、音声認識モデルを読み込んだ後で止まって結果が出ず、実際の音声認識での伸び方は確かめられていない(実機で確かめる手順 2)。

## ドラッグ

決めた方法(利用者の依頼で、左端のつまみをやめた): 途中経過の表示は、出しているあいだ表示の上のマウスの操作をすべて受ける。表示の上のクリックやスクロールは下のアプリへ通らない(受け入れ済み)。待ち受けがまわるたび(25 ミリ秒ごと)にマウスの位置とボタンを読み、表示の上で左ボタンを押すと、押したままのあいだ表示がマウスに付いて動き、離すと一番近い箇所へ吸い付く(上の「9 箇所に吸い付く」)。

- 入力の受け先を奪わない: パネルは前面に出ても入力先のアプリを手放させない種類で、枠なしのためキー入力も受けない。表示を押しても入力先のアプリは変わらないはず(実機で確かめる手順 4)。
- 入力監視権限は求めない: マウスの位置とボタンは、OS が誰にでも返す値を読むだけで、マウスの操作を見張らない。
- 制約: ドラッグは 25 ミリ秒ごとに位置を合わせるので、素早く動かすとわずかに遅れて付いてくる。

## 並行するタスクとの重なり

[入力欄がないときは整形済みテキストをクリップボードに残し、コピーしたことを画面に表示する](/tn5l1b5cjb) は進行中だが、今回直した時点では途中経過の表示のコードにその変更はまだ入っていなかった。今回の変更は該当する行だけを書き換えたので、あちらが後から同じコードを変えても上書きはしていない。幅と高さの修正の時点では、あちらのコピーの知らせ(「Copied to clipboard — press ⌘V to paste」)がすでに途中経過の表示のコードに入っていた。こちらは幅の上限の値と、制御部の途中の音声認識の段取り(書き起こす範囲)だけを書き換え、あちらの行には触れていない。今回(9 箇所、背景の不透明度、スライダー)も、コピーの知らせの文と出し方の行は変えていない。コピーの知らせは同じ板を使うので、板の不透明度の直しがそのまま効く。

## UI のサンプル

作り直した後の途中経過の表示を、裏のウィンドウの上に重ねて示す。上はメニューバー表示の「Preview Opacity」の行で、スライダーを動かすと板の不透明度だけが変わる(100% で裏がまったく見えず、文字と印は薄くならない)。左から、録音を始めた直後、話している途中、長く話して 6 行の上限に達したとき、処理中、コピーの知らせ。比べるため、作り直す前(不透明な板、2 行まで、影あり、処理中は止まった文字)を置いた。最後は画面の 9 箇所で、板をドラッグして離すと一番近い箇所(点)へ吸い付く。下の段は上へ、上の段は下へ、中央の段は上下へ伸びる。

```html
<div class="stage">
  <div class="menu">
    <div class="mi">LLM formatting: Local</div>
    <div class="sep"></div>
    <div class="slrow"><div class="sltop"><span>Preview Opacity</span><span id="opv" class="slval">40%</span></div><input id="op" type="range" min="0" max="100" value="40"></div>
    <div class="sep"></div>
    <div class="mi dim">Audio sent to the cloud this month: 0 s</div>
  </div>
  <div class="behind">
    <div class="doc">
      <h3>Weekly notes — draft</h3>
      <p>Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris.</p>
      <p>Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur. Excepteur sint occaecat cupidatat non proident.</p>
    </div>
    <div class="row">
      <div class="hud one"><span class="mark rec">●</span><span class="txt"><span class="tail">Listening…</span></span></div>
      <div class="hud"><span class="mark rec">●</span><span class="txt"><span class="fixed">明日の会議は午後三時からに変更になりました。資料は</span><span class="tail">前日までに共有して</span></span></div>
    </div>
    <div class="row">
      <div class="hud wide"><span class="mark rec">●</span><span class="txt"><span class="fixed">…ついては、各チームの進捗を五分ずつ共有してもらい、そのあと来期の予算の配分について議論します。特に新しい計測基盤の導入時期と、それに伴う運用の体制の見直しについては、事前に意見を集めておきたいので、今週中にフォームへ記入をお願いします。また、会議室は三階の大会議室に</span><span class="tail">変わります。オンラインで参加</span></span></div>
    </div>
    <div class="row">
      <div class="hud one"><span class="mark proc">●</span><span class="txt"><span class="ptext">Processing</span> <span class="dot">•</span><span class="dot">•</span><span class="dot">•</span></span></div>
      <div class="hud one"><span class="mark ok">✓</span><span class="txt"><span class="fixed">Copied to clipboard — press ⌘V to paste</span></span></div>
      <div class="old"><span class="oldmark">● </span>明日の会議は午後三時からに変更になりました。資料は前日までに共有して…</div>
    </div>
  </div>
  <div class="screen" id="screen">
    <div class="menubar"></div>
    <div class="hud one spotted" id="drag"><span class="mark rec">●</span><span class="txt"><span class="tail">Listening…</span></span></div>
    <div class="dock"></div>
  </div>
  <div class="cap" id="cap">bottom-center</div>
</div>
```

```css
.stage{font-family:-apple-system,BlinkMacSystemFont,"Hiragino Sans",sans-serif;}
.menu{width:260px;margin:0 0 10px auto;padding:5px 0;border-radius:8px;background:rgba(246,246,246,.97);box-shadow:0 4px 16px rgba(0,0,0,.2);font-size:13px;color:#222}
.mi{padding:3px 14px}.mi.dim{color:#999}
.sep{height:1px;background:#ddd;margin:5px 0}
.slrow{padding:4px 14px 6px}.sltop{display:flex;justify-content:space-between}.slval{color:#777}
.slrow input{width:100%;margin:4px 0 0}
.behind{position:relative;padding:16px;border-radius:10px;background:linear-gradient(135deg,#f4f1ea,#dfe8f3);}
.doc{color:#222;font-size:13px;line-height:1.6;margin-bottom:12px}
.doc h3{margin:0 0 6px;font-size:15px}
.row{display:flex;gap:16px;align-items:flex-end;margin:10px 0;flex-wrap:wrap}
.hud{--op:.4;display:flex;align-items:center;padding:9px 16px 9px 12px;border-radius:12px;background:rgba(16,16,20,var(--op));border:1px solid rgba(255,255,255,.16);color:#fff;font-size:13px;line-height:18px;cursor:grab;user-select:none;box-sizing:border-box;max-width:448px}
.hud:active{cursor:grabbing}
.hud.wide{max-height:126px;overflow:hidden}
.mark{width:16px;flex:none;font-size:9px;line-height:18px;align-self:flex-start}
.hud.one .mark{align-self:center}
.mark.rec{color:#ff453a;animation:pulse 1.6s ease-in-out infinite}
.mark.proc{color:rgba(255,255,255,.9);animation:pulse .8s ease-in-out infinite}
.txt{word-break:break-all}
.fixed{color:rgba(255,255,255,.95)}
.tail{color:rgba(255,255,255,.5)}
.ptext{color:rgba(255,255,255,.85)}
.dot{color:#fff}
@keyframes pulse{0%,100%{opacity:1}50%{opacity:.55}}
.old{max-width:400px;padding:10px 16px;border-radius:14px;background:rgba(30,30,32,.88);color:#fff;font-size:14px;box-shadow:0 6px 18px rgba(0,0,0,.35);display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
.oldmark{color:#ff453a}
.mark.ok{color:#32d74b}
.screen{position:relative;height:260px;margin-top:14px;border-radius:10px;overflow:hidden;background:linear-gradient(160deg,#cfd9e6,#efe6d8)}
.menubar{position:absolute;left:0;right:0;top:0;height:14px;background:rgba(255,255,255,.6)}
.dock{position:absolute;left:30%;right:30%;bottom:4px;height:18px;border-radius:6px;background:rgba(255,255,255,.5)}
.pin{position:absolute;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:50%;background:rgba(0,0,0,.3)}
.spotted{position:absolute;transition:left .18s,top .18s}
.spotted.dragging{transition:none}
.cap{font-size:12px;color:#555;margin-top:4px}
```

```js
const op=document.getElementById('op'),opv=document.getElementById('opv');
op.addEventListener('input',()=>{document.querySelectorAll('.hud').forEach(h=>h.style.setProperty('--op',op.value/100));opv.textContent=op.value+'%';});
const scr=document.getElementById('screen'),hud=document.getElementById('drag'),cap=document.getElementById('cap');
const M=12,TOP=14,BOT=24;const rows=['top','middle','bottom'],cols=['left','center','right'];
function area(){return{x:0,y:TOP,w:scr.clientWidth,h:scr.clientHeight-TOP-BOT};}
function spotPos(r,c){const a=area(),w=hud.offsetWidth,h=hud.offsetHeight;const x=c===0?a.x+M:c===1?a.x+(a.w-w)/2:a.x+a.w-M-w;const y=r===0?a.y+M:r===1?a.y+(a.h-h)/2:a.y+a.h-M-h;return[x,y];}
let cur=[2,1];function place(){const[x,y]=spotPos(cur[0],cur[1]);hud.style.left=x+'px';hud.style.top=y+'px';cap.textContent=rows[cur[0]]+'-'+cols[cur[1]];}
for(let r=0;r<3;r++)for(let c=0;c<3;c++){const p=document.createElement('div');p.className='pin';const[x,y]=spotPos(r,c);p.style.left=(x+hud.offsetWidth/2)+'px';p.style.top=(y+hud.offsetHeight/2)+'px';scr.appendChild(p);}
place();let off=null;
hud.addEventListener('pointerdown',e=>{off=[e.clientX-hud.offsetLeft,e.clientY-hud.offsetTop];hud.classList.add('dragging');hud.setPointerCapture(e.pointerId);});
hud.addEventListener('pointermove',e=>{if(!off)return;hud.style.left=(e.clientX-off[0])+'px';hud.style.top=(e.clientY-off[1])+'px';});
hud.addEventListener('pointerup',()=>{if(!off)return;off=null;hud.classList.remove('dragging');const cx=hud.offsetLeft+hud.offsetWidth/2,cy=hud.offsetTop+hud.offsetHeight/2;let best=null,bd=1e9;for(let r=0;r<3;r++)for(let c=0;c<3;c++){const[x,y]=spotPos(r,c);const d=(x+hud.offsetWidth/2-cx)**2+(y+hud.offsetHeight/2-cy)**2;if(d<bd){bd=d;best=[r,c];}}cur=best;place();});
const dots=document.querySelectorAll('.dot');const t0=performance.now();
function frame(now){const s=(now-t0)/1000;dots.forEach((d,i)=>{const c=0.5+0.5*Math.cos((s/1.2-i*0.18)*2*Math.PI);d.style.opacity=0.2+0.8*c*c;});requestAnimationFrame(frame);}
requestAnimationFrame(frame);
```

## 起動し直す手順

新しい版は `cargo build --release -p fluo` で作ってある(作り直すならプロジェクトのディレクトリで同じコマンドを打つ)。

1. いま動いている Fluo を、メニューバー表示の「Quit Fluo」で終える。
2. プロジェクトのディレクトリで `./target/release/fluo` を起動する(いつもの起動のしかたがあればそれでよい)。
3. メニューバー表示を開き、「Preview Opacity」の行にスライダーがあれば新しい版である。

前の版で動かした位置のファイルは、近い箇所に読み替えて使う。

## 実機で確かめる手順

どれも未確認である(6・7・8・10・11 は今回直したので特に見てほしい)。

1. 既定の見た目: 文字の多い画面(エディタやブラウザ)の上で録音を始める。下端の中央に、薄い半透明の板が出て裏の文字が透けて見え、赤い印がゆっくり脈打つこと。「Listening…」と赤い印が板の上下の中央にあり、上に寄っていないこと。
2. 高さと幅: 1 分ほど話し続ける。行が増えるにつれ板が上へ高くなり、2 行で止まらずに 6 行まで伸び、それ以降は先頭が「…」になり最新の内容が下に見え続けること。30 秒を過ぎても、先に話した内容が先頭に残っている(途中経過が末尾の 30 秒ぶんに縮まない)こと。板の幅が前の版の 7 割(448 ポイント程度)で止まること。ウィンドウの側だけを確かめるなら、`cargo run -p fluo-preview --example grow_check` で文字数ごとの板の幅と高さが出る(画面に一瞬出る)。
3. 処理中: 録音を終える。「Processing」の後ろの 3 つの点が左から右へ流れ、貼り付けが終わると消えること。「Processing」と点と印が板の上下の中央にあること。
4. ドラッグと入力の受け先: テキストエディタで文字を入力中に録音を始め、板の文字の上や右端など、左端以外の所を掴んで画面の上の方へドラッグする。板が付いてくること。離した後もそのまま話し続け、録音を終えたときに元のエディタへ貼り付けられること(入力先が変わっていないこと)。
5. 板の上のクリック: 板の上でクリックしても、エディタのカーソルや入力先は変わらないこと(クリックが裏のアプリに届かないのは想定どおり)。
6. 9 箇所への吸い付きと位置を保つ: 録音中に板を画面の右上の辺りへドラッグして離す。板が右上の隅(端から少し内側)へ動いて止まること。左の中ほど、中央など、ほかの箇所でも一番近い箇所へ移ること。もう一度録音すると同じ箇所に出ること。Fluo を終了して起動し直しても同じ箇所に出ること。
7. 伸びる向きとはみ出さない: 上の段(例: 右上)に置いて長く話すと板が下へ、下の段では上へ、中央の段では上下へ伸び、画面の外へ出ないこと。録音中に「システム設定 > ディスプレイ」で解像度を変えると、同じ箇所に置き直されること。画面が 2 つあれば、もう一方の画面で離すとその画面の箇所に吸い付き、次の録音もその画面に出ること。
8. 不透明度の設定ファイル: `~/.config/fluo/config.toml` の `[preview]` に `opacity = 100` と書いて保存し、録音する。板の裏がまったく見えないこと。`opacity = 0` では板の縁と文字だけになり、文字と印は薄くならないこと。`opacity = 101` は誤りとしてメニューバー表示に出て、前の値のまま動くこと。ウィンドウの側だけを確かめるなら、`cargo run -p fluo-preview --example opacity_spot_check` で不透明度ごとの板の不透明度と、9 箇所の位置が出る(画面に一瞬出る)。
9. 押下式のホットキーで録音しているあいだ(ホットキーを押したまま)でも、もう一方の手で板を掴んで動かせること。
10. メニューバー表示のスライダー: メニューバー表示を開くと、LLM 整形の項目の下に「Preview Opacity」と「40%」、その下にスライダーの 1 行があること(5 つの項目はないこと)。スライダーを動かすと、% の値が変わり、覚えた箇所に見本「Preview Opacity …% — this is how the live transcript looks」が出て板の濃さがすぐ変わること。100% で裏がまったく見えないこと。離すと一覧は開いたままで、手を止めて約 1.5 秒で見本が消えること。`~/.config/fluo/config.toml` の `[preview]` が離した値の `opacity` になり、ほかの行と注釈が残っていること。設定ファイルで `opacity = 75` と書いて保存すると、スライダーと % が 75 に合うこと。
11. コピーの知らせ: 不透明度 100% にして、入力欄のない所(デスクトップなど)で録音を終える。コピーの知らせの板も裏が見えないこと。

## 要件

- 行数が増えたら表示が高くなる。高さには上限を設け、超える分は新しい内容が見える形で収める。今は幅の上限も小さいので、合わせて見直す。
- どの画面でも、表示が画面の外へはみ出さない。大きい画面で位置や大きさが決まった後に小さい画面へ変えても、画面の中に収める。
- 見た目を洗練させる。
- 背景を透過させ、裏のウィンドウが見えるようにする。文字は読めなくてもよいほどはっきりでなくてよく、認識と処理が進んでいると分かればよい。既定はかなり薄めにする。
- 透過度を設定で変えられる。
- 掴んでドラッグして表示位置を変えられ、位置は次回も保つ。今はマウスの操作を下へ通すので、ドラッグと両立させる方法を決めてこのタスクの本文に書く。入力の受け先は奪わない。
- 処理中は、止まっていないと分かる動きのある表示にする。
- 表示の文言は英語にする。仕様を定めた Spec を合わせて直す。
- 文字と印は表示の上下の中央に置く(1 行のときも「Processing」のときも)。
- 左端のつまみは廃止し、表示のどこを掴んでドラッグしても移動できる。表示の上のクリックが下のウィンドウへ通らなくなることは受け入れる。入力の受け先は奪わない。
- 不透明度をメニューバー表示の項目から調節できる。いくつかの段階から選ぶ形などで今の値が分かるようにし、選んだ値は設定ファイルに書き戻して、起動し直さずに反映する。項目の文言は英語にする。
- 途中経過の表示の横幅を、640 ポイントの 7 割に狭める。
- 録音中、話し続ければ途中経過の表示が高さの上限まで伸びる(今は 2 行より伸びない)。原因(行数の計算、文字列の切り詰め、ウィンドウの大きさの更新、途中の音声認識が返す長さ)を調べて書き、長い文字列を渡して高さが伸びることを確かめる。
- 不透明度の項目はメニューバー表示で 1 項目にまとめ、その中にスライダーを置く。動かしているあいだ途中経過の表示の見本へすぐ反映し、今の値(%)も見える。今のメニューの作りでスライダーを置けない場合は、理由をこのタスクの本文に書いたうえで、サブメニュー 1 つ(Preview Opacity)にまとめる。文言は英語。
- 途中経過の表示の位置は、画面の 9 箇所(左・中央・右 と 上・中央・下 の組合せ)に吸い付く。ドラッグして離すと一番近い箇所へ移り、その箇所を覚えて次回もそこに出す。画面の大きさや画面そのものが変わっても同じ箇所に出て、画面の外へはみ出さない。高さが伸びる向きは箇所に合わせる(下の段は上へ、上の段は下へ、中央の段は上下へ)。複数の画面があるときは、離した画面の 9 箇所を使う。
- 不透明度 100% では背景が完全に不透明で、裏のウィンドウがまったく見えない(利用者が実機で、100% でも透けることを確かめた)。下げたときに薄くなるのは背景で、0〜100 の値がそのまま背景の不透明度になる。原因(背景の素材の半透明やぼかし、色の透明度との二重がけ、ウィンドウ全体の透明度など)を調べて書く。メニューのスライダーと設定ファイルのどちらから替えても同じになる。コピーしたことの知らせなど、同じ表示を使うものも同じ扱いにする。
- 終わりに `cargo build --release -p fluo` が通ることを確かめ、利用者が起動し直す手順を書く。

## 受け入れの条件

- 不透明度 100% で、途中経過の表示とコピーの知らせの背景から裏のウィンドウが見えない。下げると背景だけが薄くなる。
- メニューバー表示の不透明度は 1 項目で、スライダーを動かすと途中経過の表示の見本がすぐ変わり、今の値(%)が見える。離した値が設定ファイルに書き戻される。
- ドラッグして離すと、離した画面の 9 箇所のうち一番近い箇所へ吸い付き、次回もそこに出る。高さは箇所に合わせた向きへ伸び、画面の外へはみ出さない。
