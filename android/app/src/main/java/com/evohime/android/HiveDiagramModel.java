package com.evohime.android;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** Bounded, read-only presentation of the native city's real Honeycomb nodes. */
final class HiveDiagramModel {
    private static final int[] COLORS={0xff91d8ee,0xffb7aaff,0xff80dfb4,0xffffba85,0xffe6a9d8,0xffb5c8ff};
    static final int QUEEN=0,SECTOR=1,MODULE=2,AGENT=3;
    final String projectId,cityId,name;
    final boolean hasQueen,queenWorking,paused,truncated;
    final int sectorCount,moduleCount,agentCount,dispatchCount;
    private final Map<String,Marker> cells=new LinkedHashMap<>();
    private final Map<String,Agent> agents=new LinkedHashMap<>();
    private final List<Link> edges=new ArrayList<>(),dispatches=new ArrayList<>();

    static final class Marker {
        final String id,name,detail;
        final int kind,hue,color,files;
        final float x,y,radius;
        final boolean busy;
        Marker(String id,String name,String detail,int kind,float x,float y,float radius,int hue,int color,boolean busy,int files){
            this.id=id;this.name=name;this.detail=detail;this.kind=kind;this.x=x;this.y=y;this.radius=radius;
            this.hue=hue;this.color=color;this.busy=busy;this.files=files;
        }
    }
    private static final class Agent {
        final String id,name,role,sector;
        final boolean busy;
        Agent(String id,String name,String role,String sector,boolean busy){this.id=id;this.name=name;this.role=role;this.sector=sector;this.busy=busy;}
    }
    static final class Link {
        final String from,to,agent,kind,access;
        final boolean active;
        Link(String from,String to,String agent,String kind,String access,boolean active){
            this.from=from;this.to=to;this.agent=agent;this.kind=kind;this.access=access;this.active=active;
        }
    }
    static final class Bounds {
        final float left,top,right,bottom;
        Bounds(float left,float top,float right,float bottom){this.left=left;this.top=top;this.right=right;this.bottom=bottom;}
        float width(){return right-left;}
        float height(){return bottom-top;}
    }

    HiveDiagramModel(String projectId,String cityId,String name,boolean hasQueen,boolean queenWorking,boolean paused,
                     int sectorCount,int moduleCount,int agentCount,int dispatchCount,boolean truncated){
        this.projectId=projectId;this.cityId=cityId;this.name=name;this.hasQueen=hasQueen;this.queenWorking=queenWorking;this.paused=paused;
        this.sectorCount=Math.max(0,sectorCount);this.moduleCount=Math.max(0,moduleCount);
        this.agentCount=Math.max(0,agentCount);this.dispatchCount=Math.max(0,dispatchCount);this.truncated=truncated;
        if(hasQueen)cells.put(cityId+":citadel",new Marker(cityId+":citadel","",name,QUEEN,0,0,.82f,42,0xffefc577,queenWorking&&!paused,0));
    }

    private static boolean coordinate(int q,int r){return Math.abs((long)q)<=4096&&Math.abs((long)r)<=4096;}
    private static float x(int q,int r){return (float)(Math.sqrt(3)*(q+r/2.0));}
    private static float y(int r){return 1.5f*r;}
    private boolean newId(String id){return id!=null&&!id.isEmpty()&&!cells.containsKey(id)&&!agents.containsKey(id);}

    void addSector(String id,String name,String role,int q,int r){
        if(!newId(id)||!coordinate(q,r)||cells.size()>=129)return;
        cells.put(id,new Marker(id,name,role,SECTOR,x(q,r),y(r),.81f,-1,agentColor(cityId,id,role),false,0));
    }
    void addModule(String id,String name,String district,int hue,int q,int r,int files){
        if(!newId(id)||!coordinate(q,r)||cells.size()>=129)return;
        cells.put(id,new Marker(id,name,district,MODULE,x(q,r),y(r),.81f,
                Math.floorMod(hue,360),0xff8baad4,false,Math.max(0,files)));
    }
    void addAgent(String id,String name,String role,String sector,boolean busy){
        Marker owner=cells.get(sector);
        if(!newId(id)||owner==null||owner.kind!=SECTOR||agents.size()>=512)return;
        agents.put(id,new Agent(id,name,role,sector,busy));
    }
    void addEdge(String from,String to,boolean active){
        if(edges.size()<128&&!from.equals(to)&&cells.containsKey(from)&&cells.containsKey(to))
            edges.add(new Link(from,to,"","dependency","",active&&!paused));
    }
    void addDispatch(String from,String to,String agent,String kind,String access){
        from=canonicalEndpoint(from);to=canonicalEndpoint(to);
        if(!paused&&dispatches.size()<64&&!from.equals(to)&&knownEndpoint(from)&&knownEndpoint(to)
                &&(kind.equals("task")||kind.equals("report")||kind.equals("analysis")||kind.equals("decision")||kind.equals("file_access")))
            dispatches.add(new Link(from,to,agent,kind,access,true));
    }

    private String canonicalEndpoint(String id){
        return cityId.equals(id)&&cells.containsKey(cityId+":citadel")?cityId+":citadel":id;
    }
    private boolean knownEndpoint(String id){return cells.containsKey(id)||agents.containsKey(id);}

    /** Stable arrangement by native agent ID; changing busy state cannot move a marker. */
    Map<String,Marker> markers(){return markersAround(cells);}

    /** A display-only orbital projection of existing nodes; no fabricated modules or links. */
    Map<String,Marker> orbitalMarkers(){
        Map<String,Marker> projected=new LinkedHashMap<>();
        List<Marker> sectors=new ArrayList<>(),modules=new ArrayList<>();
        for(Marker marker:cells.values()){
            if(marker.kind==QUEEN)projected.put(marker.id,marker);
            else if(marker.kind==SECTOR)sectors.add(marker);
            else if(marker.kind==MODULE)modules.add(marker);
        }
        Comparator<Marker> order=Comparator.comparingDouble((Marker m)->Math.atan2(m.y,m.x)).thenComparing(m->m.id);
        sectors.sort(order);modules.sort(order);
        float radius=2.2f;
        radius=placeRings(projected,sectors,radius,2.0f,1.9f,.74f);
        placeRings(projected,modules,Math.max(3.9f,radius),1.5f,1.3f,.50f);
        return markersAround(projected);
    }
    private static float placeRings(Map<String,Marker> target,List<Marker> items,float distance,float gap,float spacing,float size){
        int offset=0;
        while(offset<items.size()){
            int count=Math.min(items.size()-offset,Math.max(1,(int)Math.floor(2*Math.PI*distance/spacing)));
            for(int i=0;i<count;i++){
                Marker m=items.get(offset+i);
                double angle=-Math.PI/2+2*Math.PI*i/count;
                target.put(m.id,new Marker(m.id,m.name,m.detail,m.kind,distance*(float)Math.cos(angle),
                        distance*(float)Math.sin(angle),size,m.hue,m.color,m.busy,m.files));
            }
            offset+=count;distance+=gap;
        }
        return distance;
    }
    static boolean englishPage(String visibleTitle){return "Hive".equals(visibleTitle);}
    boolean compactMap(){return visibleSectors()==0&&visibleModules()==0&&visibleAgents()==0;}

    private Map<String,Marker> markersAround(Map<String,Marker> anchors){
        Map<String,Marker> result=new LinkedHashMap<>(anchors);
        Map<String,List<Agent>> groups=new LinkedHashMap<>();
        for(Agent agent:agents.values())groups.computeIfAbsent(agent.sector,k->new ArrayList<>()).add(agent);
        for(Map.Entry<String,List<Agent>> entry:groups.entrySet()){
            Marker owner=anchors.get(entry.getKey());
            List<Agent> members=entry.getValue();
            members.sort(Comparator.comparing(agent->agent.id));
            int n=members.size();
            float orbital=n==1?0:.50f, radius=n<=8?.14f:.092f;
            for(int i=0;i<n;i++){
                Agent agent=members.get(i);
                double angle=2*Math.PI*i/n-Math.PI/2;
                float px=owner.x+orbital*(float)Math.cos(angle),py=owner.y+orbital*(float)Math.sin(angle);
                result.put(agent.id,new Marker(agent.id,agent.name,agent.role,AGENT,px,py,radius,-1,
                        agentColor(cityId,agent.sector,agent.id),agent.busy,0));
            }
        }
        return result;
    }

    List<Link> edges(){return edges;}
    List<Link> dispatches(){return dispatches;}
    Marker endpoint(Map<String,Marker> markers,Link link,boolean from){
        String node=from?link.from:link.to;
        Agent agent=agents.get(link.agent);
        if(agent!=null&&agent.sector.equals(node)){
            Marker marker=markers.get(agent.id);if(marker!=null)return marker;
        }
        return markers.get(node);
    }

    static Bounds bounds(Map<String,Marker> markers){
        float left=-2,top=-2,right=2,bottom=2;
        for(Marker marker:markers.values()){
            left=Math.min(left,marker.x-marker.radius);top=Math.min(top,marker.y-marker.radius);
            right=Math.max(right,marker.x+marker.radius);bottom=Math.max(bottom,marker.y+marker.radius);
        }
        return new Bounds(left,top,right,bottom);
    }
    int visibleAgents(){return agents.size();}
    int visibleDispatches(){return dispatches.size();}
    int visibleSectors(){int count=0;for(Marker item:cells.values())if(item.kind==SECTOR)count++;return count;}
    int visibleModules(){int count=0;for(Marker item:cells.values())if(item.kind==MODULE)count++;return count;}
    // Native selected-project state only. This is not task completion progress:
    // neither a current goal nor a complete checklist is in visual_map v1.
    String statusLine(boolean en){
        String queen=paused?(en?"Hive paused":"Улей на паузе"):
                !hasQueen?(en?"Queen unavailable":"Королева недоступна"):
                queenWorking?(en?"Queen working":"Королева работает"):(en?"Queen waiting":"Королева ожидает");
        int busy=0;
        for(Agent agent:agents.values())if(agent.busy)busy++;
        boolean completeAgents=visibleAgents()==agentCount;
        String workers=completeAgents?(en?"Busy agents: ":"Занятых агентов: "):
                (en?"Busy among visible agents: ":"Занятых среди показанных агентов: ");
        return queen+" · "+workers+busy;
    }
    String caption(boolean en){
        String text=en?"Sectors "+sectorCount+" · Agents "+agentCount:"Секторов "+sectorCount+" · Агентов "+agentCount;
        text+=moduleCount==0?(en?" · Module map unavailable":" · Карта модулей недоступна"):(en?" · Modules ":" · Модулей ")+moduleCount;
        text+=(en?" · Active pulses ":" · Активных импульсов ")+dispatchCount;
        if(truncated||visibleAgents()<agentCount||visibleSectors()<sectorCount||visibleModules()<moduleCount||visibleDispatches()<dispatchCount)
            text+=en?"\nPartial view: "+visibleAgents()+" agents, "+visibleSectors()+" sectors, "+visibleModules()+" modules, "+visibleDispatches()+" pulses shown":
                    "\nПоказано агентов "+visibleAgents()+", секторов "+visibleSectors()+", модулей "+visibleModules()+", импульсов "+visibleDispatches();
        return statusLine(en)+"\n"+text;
    }
    static int agentColor(String city,String sector,String name){
        return COLORS[Math.floorMod((city+"|"+sector+"|"+name).hashCode(),COLORS.length)];
    }
}
